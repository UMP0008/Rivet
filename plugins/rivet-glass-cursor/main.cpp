#include <GLES3/gl32.h>
#include <algorithm>
#include <array>
#include <chrono>
#include <cmath>
#include <cstdint>
#include <hyprland/src/Compositor.hpp>
#include <hyprland/src/devices/IPointer.hpp>
#include <hyprland/src/event/EventBus.hpp>
#include <hyprland/src/output/Monitor.hpp>
#include <hyprland/src/plugins/PluginAPI.hpp>
#include <hyprland/src/pointer/PointerManager.hpp>
#include <hyprland/src/render/Context.hpp>
#include <hyprland/src/render/Framebuffer.hpp>
#include <hyprland/src/render/Renderer.hpp>
#include <hyprland/src/render/Texture.hpp>
#include <hyprland/src/render/pass/PassElement.hpp>
#include <hyprland/src/render/pass/TexPassElement.hpp>
#include <hyprland/src/state/MonitorState.hpp>
#include <cstdio>
#include <hyprutils/math/Box.hpp>
#include <hyprutils/math/Mat3x3.hpp>
#include <hyprutils/math/Region.hpp>
#include <hyprutils/math/Vector2D.hpp>
#include <optional>
#include <string>

namespace {

inline HANDLE g_pHandle = nullptr;
inline CFunctionHook* g_pRenderCursorsHook = nullptr;
inline CHyprSignalListener g_mouseButtonListener;

// Damped harmonic spring state for click animation (0 = rest, 1 = pressed)
struct ClickSpring {
    float pos = 0.0f;
    float vel = 0.0f;
    float target = 0.0f;
    std::chrono::steady_clock::time_point lastTick = std::chrono::steady_clock::now();
    bool initialized = false;

    void onPress() {
        target = 1.0f;
        vel += 2.6f; // crisp tactile squish impulse
    }

    void onRelease() {
        target = 0.0f;
        vel -= 3.2f; // subtle viscous rebound overshoot
    }

    bool step(std::chrono::steady_clock::time_point now) {
        if (!initialized) {
            lastTick = now;
            initialized = true;
            return false;
        }
        float dt = std::chrono::duration<float>(now - lastTick).count();
        lastTick = now;
        dt = std::clamp(dt, 0.0005f, 0.04f);

        // Underdamped liquid droplet spring (stiffness=520, damping=24 -> ~8% viscous overshoot)
        constexpr float kStiffness = 520.0f;
        constexpr float kDamping = 24.0f;
        float acc = (target - pos) * kStiffness - vel * kDamping;
        vel += acc * dt;
        pos += vel * dt;
        pos = std::clamp(pos, -0.35f, 1.35f);

        if (std::fabs(target - pos) < 0.002f && std::fabs(vel) < 0.008f) {
            pos = target;
            vel = 0.0f;
            return false;
        }
        return true;
    }

    bool isActive() const {
        return std::fabs(target - pos) >= 0.002f || std::fabs(vel) >= 0.008f;
    }
};

inline ClickSpring g_spring;

// Tiny GPU-only resources (one small 160x160 VRAM patch texture + 4-vertex quad)
struct GlassGLState {
    GLuint program = 0;
    GLuint vao = 0;
    GLuint vbo = 0;
    GLuint bgTex = 0;
    int bgTexW = 0;
    int bgTexH = 0;

    GLint locCursorTex = -1;
    GLint locBgTex = -1;
    GLint locCursorSize = -1;
    GLint locCapOrigin = -1;
    GLint locBgTexSize = -1;
    GLint locCapSize = -1;
    GLint locAxisX = -1;
    GLint locAxisY = -1;
    GLint locSpring = -1;
    GLint locScale = -1;

    bool compileFailed = false;
};

inline GlassGLState g_gl;

constexpr const char* kVertSrc = R"(#version 300 es
precision highp float;
layout(location = 0) in vec2 aPosNdc;
layout(location = 1) in vec2 aUv;
out vec2 vUv;
void main() {
    vUv = aUv;
    gl_Position = vec4(aPosNdc, 0.0, 1.0);
}
)";

constexpr const char* kFragSrc = R"(#version 300 es
precision highp float;

in vec2 vUv;
out vec4 fragColor;

uniform sampler2D uCursorTex;
uniform sampler2D uBgTex;
uniform vec2 uCursorSize;
uniform vec2 uCapOrigin;
uniform vec2 uBgTexSize;
uniform vec2 uCapSize;
uniform vec2 uAxisX;
uniform vec2 uAxisY;
uniform float uSpring;
uniform float uScale;

float sampleMask(vec2 uv) {
    if (uv.x < 0.0 || uv.x > 1.0 || uv.y < 0.0 || uv.y > 1.0) {
        return 0.0;
    }
    return texture(uCursorTex, uv).a;
}

float snellDisplacement(float sinT1, float ior, float pathLen) {
    float s1 = clamp(sinT1, 0.0, 0.996);
    float c1 = sqrt(max(1.0 - s1 * s1, 1e-6));
    float s2 = clamp(s1 / max(ior, 1.01), 0.0, 0.999);
    float c2 = sqrt(max(1.0 - s2 * s2, 1e-6));
    float sinD = max(s1 * c2 - c1 * s2, 0.0);
    float cosD = max(c1 * c2 + s1 * s2, 1e-6);
    return pathLen * (sinD / cosD);
}

float schlickFresnel(float cosT1, float ior) {
    float r0 = (ior - 1.0) / (ior + 1.0);
    r0 *= r0;
    return r0 + (1.0 - r0) * pow(1.0 - clamp(cosT1, 0.0, 1.0), 5.0);
}

float computeTir(float sinT1, float ior) {
    float sinC = clamp(1.0 / max(ior, 1.05), 0.2, 0.95);
    return smoothstep(sinC * 0.56, min(sinC * 1.36, 0.96), sinT1);
}

vec3 sampleBgFb(vec2 fbPx) {
    vec2 local = clamp(fbPx - uCapOrigin, vec2(0.5), uCapSize - vec2(0.5));
    return texture(uBgTex, local / uBgTexSize).rgb;
}

void main() {
    vec2 invCursor = 1.0 / max(uCursorSize, vec2(1.0));

    // 4x RGSS supersampled cursor silhouette for crisp anti-aliased edges
    float m = 0.25 * (
        sampleMask(vUv + vec2(-0.125, -0.375) * invCursor) +
        sampleMask(vUv + vec2( 0.375, -0.125) * invCursor) +
        sampleMask(vUv + vec2(-0.375,  0.125) * invCursor) +
        sampleMask(vUv + vec2( 0.125,  0.375) * invCursor)
    );

    // Subtle soft ambient drop shadow beneath the floating glass cursor
    vec2 shUv = vUv - vec2(0.6, 1.8) * invCursor;
    float sh = sampleMask(shUv) * 0.16
             + (sampleMask(shUv + vec2(1.4, 0.0) * invCursor)
              + sampleMask(shUv + vec2(-1.4, 0.0) * invCursor)
              + sampleMask(shUv + vec2(0.0, 1.4) * invCursor)
              + sampleMask(shUv + vec2(0.0, -1.4) * invCursor)) * 0.045;
    sh = clamp(sh, 0.0, 0.28);

    if (m <= 0.005) {
        if (sh <= 0.003) {
            discard;
        }
        fragColor = vec4(0.0, 0.0, 0.0, sh);
        return;
    }

    // 16-tap smooth radial normal & rim curvature estimation on the live cursor mask
    vec2 grad = vec2(0.0);
    float covRim = 0.0;
    float covMid = 0.0;
    float covWide = 0.0;
    const float inv16 = 0.0625;
    float r1 = 0.90;
    float r2 = 2.15;
    float r3 = 4.20;
    for (int i = 0; i < 16; ++i) {
        float ang = float(i) * 0.3926990817;
        vec2 dir = vec2(cos(ang), sin(ang));
        float aRim  = sampleMask(vUv + dir * r1 * invCursor);
        float aMid  = sampleMask(vUv + dir * r2 * invCursor);
        float aWide = sampleMask(vUv + dir * r3 * invCursor);
        covRim  += aRim  * inv16;
        covMid  += aMid  * inv16;
        covWide += aWide * inv16;
        float wOut = (1.0 - aRim) * 0.50 + (1.0 - aMid) * 0.32 + (1.0 - aWide) * 0.18;
        grad += dir * wOut;
    }

    float gLen = length(grad);
    vec2 nUv = gLen > 1e-4 ? (grad / gLen) : vec2(0.0, -1.0);
    // Convert outward normal from cursor UV space to exact GL framebuffer pixel space
    vec2 nFb = nUv.x * uAxisX + nUv.y * uAxisY;
    float nFbLen = length(nFb);
    nFb = nFbLen > 1e-4 ? (nFb / nFbLen) : vec2(0.0, -1.0);

    float uRim = smoothstep(0.985, 0.36, 0.36 * covRim + 0.44 * covMid + 0.20 * covWide);
    float uSm = uRim * uRim * (3.0 - 2.0 * uRim);
    float springBoost = 1.0 + 0.36 * max(uSpring, 0.0);
    float sinRim = pow(uSm, 0.76) * 0.945;
    float cosT1 = sqrt(max(1.0 - sinRim * sinRim, 0.0));
    float bevelPx = 4.6 * max(uScale, 1.0) * springBoost;
    float zU = bevelPx * sqrt(max(1.0 - pow(uRim * 0.945, 2.0), 0.0));
    float pathLen = zU + 5.0 * max(uScale, 1.0);

    // Exact Snell's Law curved border refraction + subtle Cauchy RGB dispersion
    float iorBase = 1.50;
    float rmR = snellDisplacement(sinRim, iorBase - 0.018, pathLen);
    float rmG = snellDisplacement(sinRim, iorBase,         pathLen);
    float rmB = snellDisplacement(sinRim, iorBase + 0.024, pathLen);

    // Subtle hollow-body magnifying shift so interior gently lenses text/icons underneath
    float bodyShift = 0.85 * max(uScale, 1.0) * (1.0 - uRim) * springBoost;
    vec2 fragPx = gl_FragCoord.xy;
    vec3 col;
    col.r = sampleBgFb(fragPx - nFb * (rmR + bodyShift)).r;
    col.g = sampleBgFb(fragPx - nFb * (rmG + bodyShift)).g;
    col.b = sampleBgFb(fragPx - nFb * (rmB + bodyShift)).b;

    vec2 lightDir1 = normalize(vec2(-0.56, -0.83));
    vec2 lightDir2 = normalize(vec2( 0.54,  0.84));
    float ndl1 = max(dot(nUv, lightDir1), 0.0);
    float ndl2 = max(dot(nUv, lightDir2), 0.0);

    // Subtle 3D internal curved-shell depth
    col *= 1.0 - (0.04 + 0.16 * pow(ndl2, 1.25)) * uSm;

    // Inner-light TIR border illumination sampled radially inward from pixels under cursor
    vec3 innerCol = vec3(0.0);
    float tir = computeTir(sinRim, iorBase) * smoothstep(0.0, 0.24, uRim);
    if (tir > 0.001) {
        vec3 s1 = sampleBgFb(fragPx - nFb * (bevelPx * 0.65));
        vec3 s2 = sampleBgFb(fragPx - nFb * (bevelPx * 1.40));
        vec3 sAvg = s1 * 0.62 + s2 * 0.38;
        float lum = dot(sAvg, vec3(0.2126, 0.7152, 0.0722));
        float sat = max(sAvg.r, max(sAvg.g, sAvg.b)) - min(sAvg.r, min(sAvg.g, sAvg.b));
        float energy = smoothstep(0.14, 0.82, lum + sat * 0.65);
        innerCol = sAvg * (energy * 0.88);
        vec3 pipe = clamp(innerCol * tir * 0.65, vec3(0.0), vec3(0.80));
        col = vec3(1.0) - (vec3(1.0) - col) * (vec3(1.0) - pipe);
    }

    // Subtle external environmental Fresnel reflection (~12-15% strictly on grazing rim)
    float fresnel = schlickFresnel(cosT1, iorBase);
    float rimZone = smoothstep(0.32, 1.0, uRim);
    vec3 envCol = vec3(1.0);
    if (rimZone > 0.01) {
        vec3 e1 = sampleBgFb(fragPx + nFb * (bevelPx * 0.85));
        vec3 e2 = sampleBgFb(fragPx + nFb * (bevelPx * 1.65));
        envCol = e1 * 0.62 + e2 * 0.38;
        float envDir = 0.58 + 0.42 * min(pow(ndl1, 1.4) + 0.35 * pow(ndl2, 1.8), 1.0);
        float envFresnel = 0.30 + 0.70 * pow(max(fresnel, 0.0), 0.55);
        float envMix = min(0.18, rimZone * rimZone * envFresnel * envDir * 0.16);
        col = clamp(mix(col, envCol, envMix), 0.0, 1.0);
    }

    // Adaptive clear-glass legibility on both pure white pages and pure black terminals
    float bgLum = dot(col, vec3(0.299, 0.587, 0.114));
    // Gentle cool-white lift on dark surfaces, whisper-dark optical contour on bright surfaces
    float darkLift = 0.06 + 0.16 * pow(1.0 - bgLum, 1.8);
    col = mix(col, vec3(0.97, 0.98, 1.0), darkLift);
    float brightContour = smoothstep(0.55, 0.95, bgLum) * smoothstep(0.68, 1.0, uRim) * 0.34;
    col *= (1.0 - brightContour);

    // Crisp Schlick Fresnel grazing specular catchlight (pulses subtly on click)
    float dirLight = 0.28 + 0.72 * pow(ndl1, 1.85) + 0.32 * pow(ndl2, 2.2);
    float fMix = min(0.52, fresnel * rimZone * dirLight * (0.34 + 0.14 * max(uSpring, 0.0)));
    float inMax = max(innerCol.r, max(innerCol.g, innerCol.b));
    vec3 tint = inMax > 0.02
        ? mix(vec3(1.0), clamp(innerCol / inMax, 0.0, 1.0), clamp(inMax * 1.3, 0.0, 0.72))
        : vec3(1.0);
    if (rimZone > 0.01) {
        tint = mix(tint, envCol, 0.28);
    }
    col = clamp(mix(col, tint, fMix), 0.0, 1.0);

    // Premultiplied alpha composite with soft shadow outside silhouette
    float outAlpha = clamp(m + sh * (1.0 - m), 0.0, 1.0);
    fragColor = vec4(col * m, outAlpha);
}
)";

GLuint compileShader(GLenum type, const char* src) {
    GLuint sh = glCreateShader(type);
    glShaderSource(sh, 1, &src, nullptr);
    glCompileShader(sh);
    GLint ok = GL_FALSE;
    glGetShaderiv(sh, GL_COMPILE_STATUS, &ok);
    if (!ok) {
        char logBuf[1024] = {};
        glGetShaderInfoLog(sh, sizeof(logBuf) - 1, nullptr, logBuf);
        if (FILE* f = std::fopen("/tmp/rivet-glass-cursor.log", "a")) {
            std::fprintf(f, "Shader compile failed (type=0x%x): %s\n", type, logBuf);
            std::fclose(f);
        }
        glDeleteShader(sh);
        return 0;
    }
    return sh;
}

bool ensureGLResources(int minBgW, int minBgH) {
    if (g_gl.compileFailed)
        return false;

    if (g_gl.program == 0) {
        GLuint vs = compileShader(GL_VERTEX_SHADER, kVertSrc);
        GLuint fs = compileShader(GL_FRAGMENT_SHADER, kFragSrc);
        if (!vs || !fs) {
            if (vs) glDeleteShader(vs);
            if (fs) glDeleteShader(fs);
            g_gl.compileFailed = true;
            return false;
        }
        GLuint prog = glCreateProgram();
        glAttachShader(prog, vs);
        glAttachShader(prog, fs);
        glLinkProgram(prog);
        glDeleteShader(vs);
        glDeleteShader(fs);

        GLint linked = GL_FALSE;
        glGetProgramiv(prog, GL_LINK_STATUS, &linked);
        if (!linked) {
            char logBuf[1024] = {};
            glGetProgramInfoLog(prog, sizeof(logBuf) - 1, nullptr, logBuf);
            if (FILE* f = std::fopen("/tmp/rivet-glass-cursor.log", "a")) {
                std::fprintf(f, "Program link failed: %s\n", logBuf);
                std::fclose(f);
            }
            glDeleteProgram(prog);
            g_gl.compileFailed = true;
            return false;
        }

        g_gl.program = prog;
        g_gl.locCursorTex = glGetUniformLocation(prog, "uCursorTex");
        g_gl.locBgTex = glGetUniformLocation(prog, "uBgTex");
        g_gl.locCursorSize = glGetUniformLocation(prog, "uCursorSize");
        g_gl.locCapOrigin = glGetUniformLocation(prog, "uCapOrigin");
        g_gl.locBgTexSize = glGetUniformLocation(prog, "uBgTexSize");
        g_gl.locCapSize = glGetUniformLocation(prog, "uCapSize");
        g_gl.locAxisX = glGetUniformLocation(prog, "uAxisX");
        g_gl.locAxisY = glGetUniformLocation(prog, "uAxisY");
        g_gl.locSpring = glGetUniformLocation(prog, "uSpring");
        g_gl.locScale = glGetUniformLocation(prog, "uScale");

        glGenVertexArrays(1, &g_gl.vao);
        glGenBuffers(1, &g_gl.vbo);
        glBindVertexArray(g_gl.vao);
        glBindBuffer(GL_ARRAY_BUFFER, g_gl.vbo);
        glBufferData(GL_ARRAY_BUFFER, 16 * sizeof(float), nullptr, GL_STREAM_DRAW);
        glEnableVertexAttribArray(0);
        glVertexAttribPointer(0, 2, GL_FLOAT, GL_FALSE, 4 * sizeof(float), reinterpret_cast<void*>(0));
        glEnableVertexAttribArray(1);
        glVertexAttribPointer(1, 2, GL_FLOAT, GL_FALSE, 4 * sizeof(float), reinterpret_cast<void*>(2 * sizeof(float)));
        glBindVertexArray(0);
        glBindBuffer(GL_ARRAY_BUFFER, 0);
    }

    int targetW = std::max(160, minBgW);
    int targetH = std::max(160, minBgH);
    if (g_gl.bgTex == 0 || targetW > g_gl.bgTexW || targetH > g_gl.bgTexH) {
        if (g_gl.bgTex == 0) {
            glGenTextures(1, &g_gl.bgTex);
        }
        g_gl.bgTexW = targetW;
        g_gl.bgTexH = targetH;
        glBindTexture(GL_TEXTURE_2D, g_gl.bgTex);
        glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_MIN_FILTER, GL_LINEAR);
        glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_MAG_FILTER, GL_LINEAR);
        glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_WRAP_S, GL_CLAMP_TO_EDGE);
        glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_WRAP_T, GL_CLAMP_TO_EDGE);
        glTexImage2D(GL_TEXTURE_2D, 0, GL_RGBA8, g_gl.bgTexW, g_gl.bgTexH, 0, GL_RGBA, GL_UNSIGNED_BYTE, nullptr);
    }
    return true;
}

class CGlassCursorPassElement : public IPassElement {
  public:
    SP<Render::ITexture> tex;
    CBox                 logicalBox;
    CBox                 scaledBox;
    float                monScale = 1.0f;
    float                press    = 0.0f;

    CGlassCursorPassElement(SP<Render::ITexture> t, CBox lBox, CBox sBox, float scale, float p)
        : tex(std::move(t)), logicalBox(lBox), scaledBox(sBox), monScale(scale), press(p) {}

    bool needsLiveBlur(Render::CRenderContext&) override { return false; }
    bool needsPrecomputeBlur(Render::CRenderContext&) override { return false; }
    const char* passName() override { return "CGlassCursorPassElement"; }
    ePassElementType type() override { return EK_CUSTOM; }
    bool undiscardable(Render::CRenderContext&) override { return true; }
    bool disableSimplification(Render::CRenderContext&) override { return true; }
    std::optional<CBox> boundingBox(Render::CRenderContext&) override { return logicalBox; }

    std::vector<UP<IPassElement>> draw(Render::CRenderContext& ctx) override {
        if (!tex || tex->m_texID == 0 || !ctx.m_data.currentFB) {
            return {};
        }

        // Project cursor quad through Hyprland's exact active target projection
        Mat3x3 proj = g_pHyprRenderer
            ? g_pHyprRenderer->projectBoxToTarget(ctx, scaledBox)
            : ctx.m_data.targetProjection.projectBox(scaledBox, HYPRUTILS_TRANSFORM_NORMAL, 0.0f);
        auto m = proj.getMatrix();

        auto projectUv = [&](float u, float v) -> std::pair<float, float> {
            return {m[0] * u + m[1] * v + m[2], m[3] * u + m[4] * v + m[5]};
        };

        auto [nx00, ny00] = projectUv(0.0f, 0.0f);
        auto [nx10, ny10] = projectUv(1.0f, 0.0f);
        auto [nx01, ny01] = projectUv(0.0f, 1.0f);
        auto [nx11, ny11] = projectUv(1.0f, 1.0f);

        GLint vp[4] = {0, 0, 0, 0};
        glGetIntegerv(GL_VIEWPORT, vp);
        int fbW = vp[2] > 0 ? vp[2] : static_cast<int>(std::round(ctx.m_data.currentFB->m_size.x));
        int fbH = vp[3] > 0 ? vp[3] : static_cast<int>(std::round(ctx.m_data.currentFB->m_size.y));
        if (fbW <= 0 || fbH <= 0) {
            return {};
        }

        auto ndcToFb = [&](float nx, float ny) -> std::pair<float, float> {
            return {static_cast<float>(vp[0]) + (nx * 0.5f + 0.5f) * static_cast<float>(fbW),
                    static_cast<float>(vp[1]) + (ny * 0.5f + 0.5f) * static_cast<float>(fbH)};
        };

        auto [fx00, fy00] = ndcToFb(nx00, ny00);
        auto [fx10, fy10] = ndcToFb(nx10, ny10);
        auto [fx01, fy01] = ndcToFb(nx01, ny01);
        auto [fx11, fy11] = ndcToFb(nx11, ny11);

        float minFx = std::min({fx00, fx10, fx01, fx11});
        float maxFx = std::max({fx00, fx10, fx01, fx11});
        float minFy = std::min({fy00, fy10, fy01, fy11});
        float maxFy = std::max({fy00, fy10, fy01, fy11});

        // Tiny padded VRAM capture patch around cursor for refraction & env Fresnel
        int pad = static_cast<int>(std::ceil(14.0f * monScale));
        int capX = std::clamp(static_cast<int>(std::floor(minFx)) - pad, vp[0], vp[0] + fbW - 1);
        int capY = std::clamp(static_cast<int>(std::floor(minFy)) - pad, vp[1], vp[1] + fbH - 1);
        int capX2 = std::clamp(static_cast<int>(std::ceil(maxFx)) + pad, capX + 1, vp[0] + fbW);
        int capY2 = std::clamp(static_cast<int>(std::ceil(maxFy)) + pad, capY + 1, vp[1] + fbH);
        int capW = capX2 - capX;
        int capH = capY2 - capY;
        if (capW <= 1 || capH <= 1) {
            return {};
        }

        // Save GL state we touch so Hyprland's renderer state stays untouched
        GLint prevProg = 0, prevVao = 0, prevVbo = 0, prevActiveTex = 0;
        GLint prevTex0 = 0, prevTex1 = 0;
        GLint prevBlendSrcRgb = 0, prevBlendDstRgb = 0, prevBlendSrcA = 0, prevBlendDstA = 0;
        GLboolean prevBlend = glIsEnabled(GL_BLEND);
        GLboolean prevScissor = glIsEnabled(GL_SCISSOR_TEST);
        glGetIntegerv(GL_CURRENT_PROGRAM, &prevProg);
        glGetIntegerv(GL_VERTEX_ARRAY_BINDING, &prevVao);
        glGetIntegerv(GL_ARRAY_BUFFER_BINDING, &prevVbo);
        glGetIntegerv(GL_ACTIVE_TEXTURE, &prevActiveTex);
        glActiveTexture(GL_TEXTURE0);
        glGetIntegerv(GL_TEXTURE_BINDING_2D, &prevTex0);
        glActiveTexture(GL_TEXTURE1);
        glGetIntegerv(GL_TEXTURE_BINDING_2D, &prevTex1);
        glGetIntegerv(GL_BLEND_SRC_RGB, &prevBlendSrcRgb);
        glGetIntegerv(GL_BLEND_DST_RGB, &prevBlendDstRgb);
        glGetIntegerv(GL_BLEND_SRC_ALPHA, &prevBlendSrcA);
        glGetIntegerv(GL_BLEND_DST_ALPHA, &prevBlendDstA);

        if (!ensureGLResources(capW, capH)) {
            glActiveTexture(GL_TEXTURE0);
            glBindTexture(GL_TEXTURE_2D, static_cast<GLuint>(prevTex0));
            glActiveTexture(GL_TEXTURE1);
            glBindTexture(GL_TEXTURE_2D, static_cast<GLuint>(prevTex1));
            glActiveTexture(static_cast<GLenum>(prevActiveTex));
            // Fallback to normal cursor pass element so cursor never disappears
            CTexPassElement::SRenderData td;
            td.tex = tex;
            td.box = logicalBox;
            std::vector<UP<IPassElement>> fallback;
            fallback.emplace_back(makeUnique<CTexPassElement>(std::move(td)));
            return fallback;
        }

        // 1) Copy tiny live framebuffer patch under cursor (VRAM-to-VRAM, ~0.01ms)
        glActiveTexture(GL_TEXTURE1);
        glBindTexture(GL_TEXTURE_2D, g_gl.bgTex);
        glCopyTexSubImage2D(GL_TEXTURE_2D, 0, 0, 0, capX, capY, capW, capH);

        // 2) Bind live cursor silhouette texture
        glActiveTexture(GL_TEXTURE0);
        glBindTexture(GL_TEXTURE_2D, tex->m_texID);

        // 3) Draw single 4-vertex refracting Liquid Glass cursor quad
        float axisX0 = fx10 - fx00, axisX1 = fy10 - fy00;
        float axisXLen = std::hypot(axisX0, axisX1);
        if (axisXLen > 1e-4f) { axisX0 /= axisXLen; axisX1 /= axisXLen; } else { axisX0 = 1.0f; axisX1 = 0.0f; }

        float axisY0 = fx01 - fx00, axisY1 = fy01 - fy00;
        float axisYLen = std::hypot(axisY0, axisY1);
        if (axisYLen > 1e-4f) { axisY0 /= axisYLen; axisY1 /= axisYLen; } else { axisY0 = 0.0f; axisY1 = 1.0f; }

        const float verts[16] = {
            nx00, ny00, 0.0f, 0.0f,
            nx10, ny10, 1.0f, 0.0f,
            nx01, ny01, 0.0f, 1.0f,
            nx11, ny11, 1.0f, 1.0f,
        };

        glDisable(GL_SCISSOR_TEST);
        glEnable(GL_BLEND);
        glBlendFunc(GL_ONE, GL_ONE_MINUS_SRC_ALPHA);

        glUseProgram(g_gl.program);
        glUniform1i(g_gl.locCursorTex, 0);
        glUniform1i(g_gl.locBgTex, 1);
        glUniform2f(g_gl.locCursorSize, static_cast<float>(tex->m_size.x), static_cast<float>(tex->m_size.y));
        glUniform2f(g_gl.locCapOrigin, static_cast<float>(capX), static_cast<float>(capY));
        glUniform2f(g_gl.locBgTexSize, static_cast<float>(g_gl.bgTexW), static_cast<float>(g_gl.bgTexH));
        glUniform2f(g_gl.locCapSize, static_cast<float>(capW), static_cast<float>(capH));
        glUniform2f(g_gl.locAxisX, axisX0, axisX1);
        glUniform2f(g_gl.locAxisY, axisY0, axisY1);
        glUniform1f(g_gl.locSpring, press);
        glUniform1f(g_gl.locScale, monScale);

        glBindVertexArray(g_gl.vao);
        glBindBuffer(GL_ARRAY_BUFFER, g_gl.vbo);
        glBufferSubData(GL_ARRAY_BUFFER, 0, sizeof(verts), verts);
        glDrawArrays(GL_TRIANGLE_STRIP, 0, 4);

        static bool s_loggedDraw = false;
        if (!s_loggedDraw) {
            s_loggedDraw = true;
            GLenum err = glGetError();
            if (FILE* f = std::fopen("/tmp/rivet-glass-cursor.log", "a")) {
                std::fprintf(
                    f,
                    "DRAW ok: tex=%u size=(%.1f,%.1f) vp=(%d,%d,%d,%d) ndc=[(%.3f,%.3f)-(%.3f,%.3f)] cap=(%d,%d,%d,%d) glErr=0x%x\n",
                    tex->m_texID, tex->m_size.x, tex->m_size.y,
                    vp[0], vp[1], vp[2], vp[3],
                    nx00, ny00, nx11, ny11,
                    capX, capY, capW, capH, err
                );
                std::fclose(f);
            }
        }

        // Restore GL state cleanly
        glBindVertexArray(static_cast<GLuint>(prevVao));
        glBindBuffer(GL_ARRAY_BUFFER, static_cast<GLuint>(prevVbo));
        glUseProgram(static_cast<GLuint>(prevProg));
        glActiveTexture(GL_TEXTURE0);
        glBindTexture(GL_TEXTURE_2D, static_cast<GLuint>(prevTex0));
        glActiveTexture(GL_TEXTURE1);
        glBindTexture(GL_TEXTURE_2D, static_cast<GLuint>(prevTex1));
        glActiveTexture(static_cast<GLenum>(prevActiveTex));
        glBlendFuncSeparate(
            static_cast<GLenum>(prevBlendSrcRgb),
            static_cast<GLenum>(prevBlendDstRgb),
            static_cast<GLenum>(prevBlendSrcA),
            static_cast<GLenum>(prevBlendDstA)
        );
        if (!prevBlend) glDisable(GL_BLEND);
        if (prevScissor) glEnable(GL_SCISSOR_TEST);

        return {};
    }
};

using RenderSoftwareCursorsFn = void (*)(
    Pointer::CPointerManager* thisptr,
    Render::CRenderContext& ctx,
    PHLMONITOR pMonitor,
    const Time::steady_tp& now,
    CRegion& damage,
    std::optional<Vector2D> overridePos,
    bool screencopy,
    bool forceRender
);

void hkRenderSoftwareCursorsFor(
    Pointer::CPointerManager* thisptr,
    Render::CRenderContext& ctx,
    PHLMONITOR pMonitor,
    const Time::steady_tp& now,
    CRegion& damage,
    std::optional<Vector2D> overridePos,
    bool screencopy,
    bool forceRender
) {
    auto orig = reinterpret_cast<RenderSoftwareCursorsFn>(g_pRenderCursorsHook->m_original);

    static bool s_loggedEntry = false;
    if (!s_loggedEntry) {
        s_loggedEntry = true;
        if (FILE* f = std::fopen("/tmp/rivet-glass-cursor.log", "a")) {
            std::fprintf(f, "HOOK ENTRY: pMon=%p pass=%p screencopy=%d force=%d\n",
                static_cast<void*>(pMonitor.get()), static_cast<void*>(ctx.m_currentPass),
                screencopy ? 1 : 0, forceRender ? 1 : 0);
            std::fclose(f);
        }
    }

    // Advance spring click animation; only schedule next frame while spring is moving
    bool stillAnimating = g_spring.step(std::chrono::steady_clock::now());
    if (stillAnimating && pMonitor) {
        thisptr->damageCursor(pMonitor, false);
    }

    // Fallback safely on screencopy or missing monitor
    Render::CRenderPass* targetPass = ctx.m_currentPass ? ctx.m_currentPass : &ctx.m_pass;
    if (screencopy || !pMonitor || !targetPass) {
        orig(thisptr, ctx, pMonitor, now, damage, overridePos, screencopy, forceRender);
        return;
    }

    auto tex = thisptr->getCurrentCursorTexture();
    static bool s_loggedHook = false;
    if (!s_loggedHook) {
        s_loggedHook = true;
        if (FILE* f = std::fopen("/tmp/rivet-glass-cursor.log", "a")) {
            std::fprintf(
                f,
                "HOOK called: m_currentPass=%p tex=%u size=(%.1f,%.1f) pos=(%.1f,%.1f) monPos=(%.1f,%.1f) scale=%.2f\n",
                static_cast<void*>(ctx.m_currentPass),
                tex ? tex->m_texID : 0u,
                tex ? tex->m_size.x : 0.0,
                tex ? tex->m_size.y : 0.0,
                thisptr->position().x,
                thisptr->position().y,
                pMonitor->m_position.x,
                pMonitor->m_position.y,
                pMonitor->m_scale
            );
            std::fclose(f);
        }
    }
    if (!tex || tex->m_texID == 0 || tex->m_size.x < 1.0 || tex->m_size.y < 1.0) {
        orig(thisptr, ctx, pMonitor, now, damage, overridePos, screencopy, forceRender);
        return;
    }

    // Determine monitor-local cursor position in logical coordinates
    Vector2D localPos = overridePos.has_value()
        ? overridePos.value()
        : (thisptr->position() - pMonitor->m_position);

    // Skip if cursor is outside this monitor (unless forceRender)
    if (!forceRender) {
        if (localPos.x < -64.0 || localPos.y < -64.0
            || localPos.x > pMonitor->m_size.x + 64.0
            || localPos.y > pMonitor->m_size.y + 64.0) {
            return;
        }
    }

    Vector2D hotspot = thisptr->hotspot();
    Vector2D logicalSize = thisptr->cursorSizeLogical();
    if (logicalSize.x < 1.0 || logicalSize.y < 1.0) {
        logicalSize = tex->m_size / std::max(1.0f, pMonitor->m_scale);
    }

    // Spring click droplet compression anchored strictly at the hotspot tip
    float press = std::clamp(g_spring.pos, -0.25f, 1.25f);
    float clickScale = 1.0f - 0.13f * press;
    Vector2D scaledSize = logicalSize * static_cast<double>(clickScale);
    Vector2D scaledHotspot = hotspot * static_cast<double>(clickScale);

    CBox logicalBox = {
        localPos.x - scaledHotspot.x,
        localPos.y - scaledHotspot.y,
        scaledSize.x,
        scaledSize.y
    };

    float monScale = std::max(0.5f, pMonitor->m_scale);
    CBox scaledBox = {
        logicalBox.x * monScale,
        logicalBox.y * monScale,
        logicalBox.w * monScale,
        logicalBox.h * monScale
    };

    targetPass->add(makeUnique<CGlassCursorPassElement>(tex, logicalBox, scaledBox, monScale, press));
}

void damageAllMonitorCursors() {
    if (!State::monitorState() || !Pointer::mgr())
        return;
    for (auto& m : State::monitorState()->monitors()) {
        if (m) {
            Pointer::mgr()->damageCursor(m, false);
        }
    }
}

} // namespace

APICALL EXPORT std::string PLUGIN_API_VERSION() {
    return HYPRLAND_API_VERSION;
}

APICALL EXPORT PLUGIN_DESCRIPTION_INFO PLUGIN_INIT(HANDLE handle) {
    g_pHandle = handle;

    const std::string HASH = __hyprland_api_get_hash();
    const std::string CLIENT_HASH = __hyprland_api_get_client_hash();
    if (HASH != CLIENT_HASH) {
        HyprlandAPI::addNotification(
            g_pHandle,
            "[rivet-glass-cursor] Hyprland ABI mismatch; run plugins/rivet-glass-cursor/build.sh",
            CHyprColor{1.0, 0.35, 0.35, 1.0},
            5000.0f
        );
        throw std::runtime_error("[rivet-glass-cursor] Version mismatch");
    }

    auto matches = HyprlandAPI::findFunctionsByName(g_pHandle, "renderSoftwareCursorsFor");
    if (matches.empty()) {
        throw std::runtime_error("[rivet-glass-cursor] Failed to locate renderSoftwareCursorsFor");
    }

    g_pRenderCursorsHook = HyprlandAPI::createFunctionHook(
        g_pHandle,
        matches[0].address,
        reinterpret_cast<void*>(&hkRenderSoftwareCursorsFor)
    );
    if (!g_pRenderCursorsHook || !g_pRenderCursorsHook->hook()) {
        throw std::runtime_error("[rivet-glass-cursor] Failed to hook renderSoftwareCursorsFor");
    }

    g_mouseButtonListener = Event::bus()->m_events.input.mouse.button.listen(
        [](IPointer::SButtonEvent ev, Event::SCallbackInfo&) {
            if (ev.state == WL_POINTER_BUTTON_STATE_PRESSED) {
                g_spring.onPress();
            } else {
                g_spring.onRelease();
            }
            damageAllMonitorCursors();
        }
    );

    if (Pointer::mgr()) {
        Pointer::mgr()->lockSoftwareAll();
        damageAllMonitorCursors();
    }

    if (FILE* f = std::fopen("/tmp/rivet-glass-cursor.log", "a")) {
        std::fprintf(f, "PLUGIN_INIT ok: matches=%zu addr=%p monitors=%zu\n",
            matches.size(), matches[0].address,
            State::monitorState() ? State::monitorState()->monitors().size() : 0ul);
        std::fclose(f);
    }

    return {"rivet-glass-cursor", "Real-time refracting Liquid Glass cursor with spring click animation", "Rivet", "0.1.0"};
}

APICALL EXPORT void PLUGIN_EXIT() {
    g_mouseButtonListener.reset();
    if (g_pRenderCursorsHook) {
        g_pRenderCursorsHook->unhook();
        HyprlandAPI::removeFunctionHook(g_pHandle, g_pRenderCursorsHook);
        g_pRenderCursorsHook = nullptr;
    }
    if (Pointer::mgr()) {
        Pointer::mgr()->unlockSoftwareAll();
        damageAllMonitorCursors();
    }
}
