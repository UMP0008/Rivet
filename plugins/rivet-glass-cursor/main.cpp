#include <GLES3/gl32.h>
#include <algorithm>
#include <array>
#include <chrono>
#include <cmath>
#include <cstdint>
#include <cstdio>
#include <hyprland/src/Compositor.hpp>
#include <hyprland/src/devices/IPointer.hpp>
#include <hyprland/src/event/EventBus.hpp>
#include <hyprland/src/output/Monitor.hpp>
#include <hyprland/src/plugins/PluginAPI.hpp>
#include <hyprland/src/pointer/PointerManager.hpp>
#include <hyprland/src/render/Context.hpp>
#include <hyprland/src/render/Framebuffer.hpp>
#include <hyprland/src/render/OpenGL.hpp>
#include <hyprland/src/render/Renderer.hpp>
#include <hyprland/src/render/Texture.hpp>
#include <hyprland/src/render/pass/PassElement.hpp>
#include <hyprland/src/render/pass/TexPassElement.hpp>
#include <hyprland/src/state/MonitorState.hpp>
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
inline CHyprSignalListener g_mouseMoveListener;
inline std::optional<CBox> g_lastDamagedGlobalBox;

// Damped harmonic spring state for click animation (0 = rest, 1 = pressed)
struct ClickSpring {
    float pos = 0.0f;
    float vel = 0.0f;
    float target = 0.0f;
    std::chrono::steady_clock::time_point lastTick = std::chrono::steady_clock::now();
    bool initialized = false;

    void onPress() {
        target = 1.0f;
        vel += 2.8f; // crisp tactile squish impulse
    }

    void onRelease() {
        target = 0.0f;
        vel -= 3.4f; // subtle viscous rebound overshoot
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
};

inline ClickSpring g_spring;

struct GlassGLState {
    GLuint program = 0;
    GLuint vao = 0;
    GLuint vbo = 0;
    GLuint bgTex = 0;
    int bgTexW = 0;
    int bgTexH = 0;

    GLint locBgTex = -1;
    GLint locQuadLogical = -1;
    GLint locHotspotOffset = -1;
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

uniform sampler2D uBgTex;
uniform vec2 uQuadLogical;
uniform vec2 uHotspotOffset;
uniform vec2 uCapOrigin;
uniform vec2 uBgTexSize;
uniform vec2 uCapSize;
uniform vec2 uAxisX;
uniform vec2 uAxisY;
uniform float uSpring;
uniform float uScale;

// Exact 2D triangle SDF (IQ)
float sdTriangle(vec2 p, vec2 p0, vec2 p1, vec2 p2) {
    vec2 e0 = p1 - p0, e1 = p2 - p1, e2 = p0 - p2;
    vec2 v0 = p - p0,  v1 = p - p1,  v2 = p - p2;
    vec2 pq0 = v0 - e0 * clamp(dot(v0, e0) / dot(e0, e0), 0.0, 1.0);
    vec2 pq1 = v1 - e1 * clamp(dot(v1, e1) / dot(e1, e1), 0.0, 1.0);
    vec2 pq2 = v2 - e2 * clamp(dot(v2, e2) / dot(e2, e2), 0.0, 1.0);
    float s = sign(e0.x * e2.y - e0.y * e2.x);
    vec2 d = min(min(
        vec2(dot(pq0, pq0), s * (v0.x * e0.y - v0.y * e0.x)),
        vec2(dot(pq1, pq1), s * (v1.x * e1.y - v1.y * e1.x))),
        vec2(dot(pq2, pq2), s * (v2.x * e2.y - v2.y * e2.x)));
    return -sqrt(d.x) * sign(d.y);
}

// Exact 2D capsule / segment SDF
float sdSegment(vec2 p, vec2 a, vec2 b) {
    vec2 pa = p - a, ba = b - a;
    float h = clamp(dot(pa, ba) / dot(ba, ba), 0.0, 1.0);
    return length(pa - ba * h);
}

float smin(float a, float b, float k) {
    float h = clamp(0.5 + 0.5 * (b - a) / k, 0.0, 1.0);
    return mix(b, a, h) - k * h * (1.0 - h);
}

// Sleek Apple-inspired rounded Liquid Glass pointer SDF anchored at (0, 0) tip
float sdGlassPointer(vec2 p) {
    float dTri = sdTriangle(p, vec2(1.15, 1.15), vec2(1.15, 14.5), vec2(11.1, 10.6)) - 1.10;
    float dStem = sdSegment(p, vec2(4.6, 10.2), vec2(7.7, 17.2)) - 1.50;
    return smin(dTri, dStem, 1.0);
}

vec2 pointerNormal(vec2 p) {
    const float e = 0.08;
    vec2 g = vec2(
        sdGlassPointer(p + vec2(e, 0.0)) - sdGlassPointer(p - vec2(e, 0.0)),
        sdGlassPointer(p + vec2(0.0, e)) - sdGlassPointer(p - vec2(0.0, e))
    );
    float len = length(g);
    return len > 1e-5 ? (g / len) : vec2(0.0, -1.0);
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
    // Pointer-local logical coordinates with tip at (0, 0)
    vec2 p = vUv * uQuadLogical - uHotspotOffset;

    // Spring click droplet compression anchored strictly at (0, 0) tip
    float clickScale = 1.0 - 0.14 * clamp(uSpring, -0.25, 1.25);
    vec2 ps = p / max(clickScale, 0.65);

    // 4x RGSS supersampled AA edge coverage
    float pxStep = 1.0 / max(uScale, 1.0);
    float aa = 0.65 * pxStep;
    float d = sdGlassPointer(ps);
    float mask = 0.25 * (
        smoothstep(aa, -aa, sdGlassPointer(ps + vec2(-0.125, -0.375) * pxStep)) +
        smoothstep(aa, -aa, sdGlassPointer(ps + vec2( 0.375, -0.125) * pxStep)) +
        smoothstep(aa, -aa, sdGlassPointer(ps + vec2(-0.375,  0.125) * pxStep)) +
        smoothstep(aa, -aa, sdGlassPointer(ps + vec2( 0.125,  0.375) * pxStep))
    );

    // Whisper-soft floating elevation shadow clamped strictly inside the quad bounds
    vec2 edgeMargin = min(vUv * uQuadLogical, (vec2(1.0) - vUv) * uQuadLogical);
    float quadEdgeFade = smoothstep(0.0, 2.0, min(edgeMargin.x, edgeMargin.y));
    float dSh = sdGlassPointer(ps - vec2(0.55, 1.45));
    float sh = (dSh >= 0.0 && dSh < 3.6 ? pow(1.0 - dSh / 3.6, 2.2) * 0.24 : (dSh < 0.0 ? 0.24 : 0.0)) * quadEdgeFade;

    if (mask <= 0.002) {
        if (sh <= 0.003) {
            discard;
        }
        fragColor = vec4(0.0, 0.0, 0.0, sh);
        return;
    }

    float edgeDist = max(-d, 0.0);
    vec2 nUv = pointerNormal(ps);
    vec2 nFb = nUv.x * uAxisX + nUv.y * uAxisY;
    float nFbLen = length(nFb);
    nFb = nFbLen > 1e-4 ? (nFb / nFbLen) : vec2(0.0, -1.0);

    float springBoost = 1.0 + 0.35 * max(uSpring, 0.0);
    float bwLogical = 3.4 * springBoost;
    float uRim = clamp(1.0 - edgeDist / bwLogical, 0.0, 1.0);
    float uSm = uRim * uRim * (3.0 - 2.0 * uRim);
    float sinRim = pow(uSm, 0.76) * 0.945;
    float cosT1 = sqrt(max(1.0 - sinRim * sinRim, 0.0));

    float bwPx = bwLogical * max(uScale, 1.0);
    float zU = bwPx * sqrt(max(1.0 - pow(uRim * 0.945, 2.0), 0.0));
    float pathLen = zU + 5.5 * max(uScale, 1.0);

    // Exact Snell's Law curved border refraction + subtle Cauchy RGB dispersion
    float iorBase = 1.50;
    float rmR = snellDisplacement(sinRim, iorBase - 0.018, pathLen);
    float rmG = snellDisplacement(sinRim, iorBase,         pathLen);
    float rmB = snellDisplacement(sinRim, iorBase + 0.024, pathLen);

    // Subtle hollow-body lens shift in the center of the pointer
    float bodyShift = 1.1 * max(uScale, 1.0) * (1.0 - uRim) * springBoost;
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

    // Inner-light TIR border illumination sampled inward from pixels under pointer
    vec3 innerCol = vec3(0.0);
    float tir = computeTir(sinRim, iorBase) * smoothstep(0.0, 0.24, uRim);
    if (tir > 0.001) {
        vec3 s1 = sampleBgFb(fragPx - nFb * (bwPx * 0.65));
        vec3 s2 = sampleBgFb(fragPx - nFb * (bwPx * 1.35));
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
        vec3 e1 = sampleBgFb(fragPx + nFb * (bwPx * 0.85));
        vec3 e2 = sampleBgFb(fragPx + nFb * (bwPx * 1.65));
        envCol = e1 * 0.62 + e2 * 0.38;
        float envDir = 0.58 + 0.42 * min(pow(ndl1, 1.4) + 0.35 * pow(ndl2, 1.8), 1.0);
        float envFresnel = 0.30 + 0.70 * pow(max(fresnel, 0.0), 0.55);
        float envMix = min(0.18, rimZone * rimZone * envFresnel * envDir * 0.16);
        col = clamp(mix(col, envCol, envMix), 0.0, 1.0);
    }

    // Adaptive clear-glass contrast so pointer stays crystal-clear on BOTH white pages & black terminals
    float bgLum = dot(col, vec3(0.299, 0.587, 0.114));
    float darkLift = 0.08 + 0.22 * pow(1.0 - bgLum, 1.75);
    col = mix(col, vec3(0.97, 0.98, 1.0), darkLift);
    float brightRim = smoothstep(0.52, 0.95, bgLum) * smoothstep(0.62, 1.0, uRim) * 0.38;
    col *= (1.0 - brightRim);

    // Crisp Schlick Fresnel grazing specular catchlight (pulses gently on click)
    float dirLight = 0.30 + 0.70 * pow(ndl1, 1.8) + 0.34 * pow(ndl2, 2.2);
    float fMix = min(0.58, fresnel * rimZone * dirLight * (0.38 + 0.16 * max(uSpring, 0.0)));
    float inMax = max(innerCol.r, max(innerCol.g, innerCol.b));
    vec3 tint = inMax > 0.02
        ? mix(vec3(1.0), clamp(innerCol / inMax, 0.0, 1.0), clamp(inMax * 1.25, 0.0, 0.68))
        : vec3(1.0);
    if (rimZone > 0.01) {
        tint = mix(tint, envCol, 0.26);
    }
    col = clamp(mix(col, tint, fMix), 0.0, 1.0);

    float outAlpha = clamp(mask + sh * (1.0 - mask), 0.0, 1.0);
    fragColor = vec4(col * mask, outAlpha);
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
        g_gl.locBgTex = glGetUniformLocation(prog, "uBgTex");
        g_gl.locQuadLogical = glGetUniformLocation(prog, "uQuadLogical");
        g_gl.locHotspotOffset = glGetUniformLocation(prog, "uHotspotOffset");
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
    CBox     logicalBox;
    CBox     scaledBox;
    CRegion  clipDamage;
    Vector2D hotspotOffset;
    float    monScale = 1.0f;
    float    press    = 0.0f;
    bool     force    = false;

    CGlassCursorPassElement(
        CBox lBox,
        CBox sBox,
        CRegion dmg,
        Vector2D hsOff,
        float scale,
        float p,
        bool forceRender
    )
        : logicalBox(lBox)
        , scaledBox(sBox)
        , clipDamage(std::move(dmg))
        , hotspotOffset(hsOff)
        , monScale(scale)
        , press(p)
        , force(forceRender) {}

    bool needsLiveBlur(Render::CRenderContext&) override { return false; }
    bool needsPrecomputeBlur(Render::CRenderContext&) override { return false; }
    const char* passName() override { return "CGlassCursorPassElement"; }
    ePassElementType type() override { return EK_CUSTOM; }
    bool undiscardable(Render::CRenderContext&) override { return true; }
    bool disableSimplification(Render::CRenderContext&) override { return true; }
    std::optional<CBox> boundingBox(Render::CRenderContext&) override { return logicalBox; }

    std::vector<UP<IPassElement>> draw(Render::CRenderContext& ctx) override {
        if (!ctx.m_data.currentFB) {
            return {};
        }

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

        // Save GL state we touch
        GLint prevProg = 0, prevVao = 0, prevVbo = 0, prevActiveTex = 0;
        GLint prevTex0 = 0, prevDrawFb = 0, prevReadFb = 0;
        GLint prevScissorBox[4] = {0, 0, 0, 0};
        GLint prevBlendSrcRgb = 0, prevBlendDstRgb = 0, prevBlendSrcA = 0, prevBlendDstA = 0;
        GLboolean prevBlend = glIsEnabled(GL_BLEND);
        GLboolean prevScissor = glIsEnabled(GL_SCISSOR_TEST);
        glGetIntegerv(GL_CURRENT_PROGRAM, &prevProg);
        glGetIntegerv(GL_VERTEX_ARRAY_BINDING, &prevVao);
        glGetIntegerv(GL_ARRAY_BUFFER_BINDING, &prevVbo);
        glGetIntegerv(GL_ACTIVE_TEXTURE, &prevActiveTex);
        glGetIntegerv(GL_DRAW_FRAMEBUFFER_BINDING, &prevDrawFb);
        glGetIntegerv(GL_READ_FRAMEBUFFER_BINDING, &prevReadFb);
        glGetIntegerv(GL_SCISSOR_BOX, prevScissorBox);
        glActiveTexture(GL_TEXTURE0);
        glGetIntegerv(GL_TEXTURE_BINDING_2D, &prevTex0);
        glGetIntegerv(GL_BLEND_SRC_RGB, &prevBlendSrcRgb);
        glGetIntegerv(GL_BLEND_DST_RGB, &prevBlendDstRgb);
        glGetIntegerv(GL_BLEND_SRC_ALPHA, &prevBlendSrcA);
        glGetIntegerv(GL_BLEND_DST_ALPHA, &prevBlendDstA);

        if (!ensureGLResources(capW, capH)) {
            glActiveTexture(GL_TEXTURE0);
            glBindTexture(GL_TEXTURE_2D, static_cast<GLuint>(prevTex0));
            glActiveTexture(static_cast<GLenum>(prevActiveTex));
            return {};
        }

        // 1) Copy tiny live patch from the exact active DRAW framebuffer (VRAM-to-VRAM, ~0.01ms)
        glBindFramebuffer(GL_READ_FRAMEBUFFER, static_cast<GLuint>(prevDrawFb));
        glActiveTexture(GL_TEXTURE0);
        glBindTexture(GL_TEXTURE_2D, g_gl.bgTex);
        glCopyTexSubImage2D(GL_TEXTURE_2D, 0, 0, 0, capX, capY, capW, capH);
        glBindFramebuffer(GL_READ_FRAMEBUFFER, static_cast<GLuint>(prevReadFb));

        // 2) Draw single 4-vertex analytical SDF Liquid Glass pointer quad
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

        glEnable(GL_BLEND);
        glBlendFunc(GL_ONE, GL_ONE_MINUS_SRC_ALPHA);

        glUseProgram(g_gl.program);
        glUniform1i(g_gl.locBgTex, 0);
        glUniform2f(g_gl.locQuadLogical, static_cast<float>(logicalBox.w), static_cast<float>(logicalBox.h));
        glUniform2f(g_gl.locHotspotOffset, static_cast<float>(hotspotOffset.x), static_cast<float>(hotspotOffset.y));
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

        // Strictly scissor to Hyprland's damaged rects so we NEVER draw onto
        // un-redrawn swapchain pixels (prevents trails & recursive refraction feedback)
        if (force || clipDamage.empty()) {
            if (Render::GL::g_pHyprOpenGL) {
                Render::GL::g_pHyprOpenGL->scissor(ctx, scaledBox);
            }
            glDrawArrays(GL_TRIANGLE_STRIP, 0, 4);
        } else {
            for (const auto& r : clipDamage.getRects()) {
                CBox sb = {
                    static_cast<double>(r.x1) * monScale,
                    static_cast<double>(r.y1) * monScale,
                    static_cast<double>(r.x2 - r.x1) * monScale,
                    static_cast<double>(r.y2 - r.y1) * monScale
                };
                if (sb.w <= 0.0 || sb.h <= 0.0)
                    continue;
                if (Render::GL::g_pHyprOpenGL) {
                    Render::GL::g_pHyprOpenGL->scissor(ctx, sb);
                }
                glDrawArrays(GL_TRIANGLE_STRIP, 0, 4);
            }
        }

        // Restore GL state cleanly
        glBindVertexArray(static_cast<GLuint>(prevVao));
        glBindBuffer(GL_ARRAY_BUFFER, static_cast<GLuint>(prevVbo));
        glUseProgram(static_cast<GLuint>(prevProg));
        glActiveTexture(GL_TEXTURE0);
        glBindTexture(GL_TEXTURE_2D, static_cast<GLuint>(prevTex0));
        glActiveTexture(static_cast<GLenum>(prevActiveTex));
        glBlendFuncSeparate(
            static_cast<GLenum>(prevBlendSrcRgb),
            static_cast<GLenum>(prevBlendDstRgb),
            static_cast<GLenum>(prevBlendSrcA),
            static_cast<GLenum>(prevBlendDstA)
        );
        if (!prevBlend) glDisable(GL_BLEND);
        glScissor(prevScissorBox[0], prevScissorBox[1], prevScissorBox[2], prevScissorBox[3]);
        if (prevScissor) glEnable(GL_SCISSOR_TEST);
        else glDisable(GL_SCISSOR_TEST);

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

    // Advance spring click animation; only schedule next frame while spring is moving
    bool stillAnimating = g_spring.step(std::chrono::steady_clock::now());
    if (stillAnimating && pMonitor) {
        thisptr->damageCursor(pMonitor, false);
    }

    Render::CRenderPass* targetPass = ctx.m_currentPass ? ctx.m_currentPass : &ctx.m_pass;
    if (screencopy || !pMonitor || !targetPass) {
        orig(thisptr, ctx, pMonitor, now, damage, overridePos, screencopy, forceRender);
        return;
    }

    Vector2D localPos = overridePos.has_value()
        ? overridePos.value()
        : (thisptr->position() - pMonitor->m_position);

    if (!forceRender) {
        if (localPos.x < -64.0 || localPos.y < -64.0
            || localPos.x > pMonitor->m_size.x + 64.0
            || localPos.y > pMonitor->m_size.y + 64.0) {
            return;
        }
    }

    // Match Hyprland's EXACT cursor damage box so Hyprland's damage ring
    // always clears 100% of our drawn pixels across every swapchain buffer
    CBox globalBox = thisptr->getCursorBoxGlobal();
    Vector2D hotspot = thisptr->hotspot();
    double boxW = globalBox.w >= 8.0 ? globalBox.w : 24.0;
    double boxH = globalBox.h >= 8.0 ? globalBox.h : 24.0;
    CBox logicalBox = overridePos.has_value()
        ? CBox{overridePos->x - hotspot.x, overridePos->y - hotspot.y, boxW, boxH}
        : CBox{globalBox.x - pMonitor->m_position.x, globalBox.y - pMonitor->m_position.y, boxW, boxH};

    // Only draw if Hyprland's current damage region actually overlaps the cursor box!
    CRegion clipDamage = damage;
    clipDamage.intersect(logicalBox.x, logicalBox.y, logicalBox.w, logicalBox.h);
    if (!forceRender && clipDamage.empty()) {
        return;
    }

    Vector2D hsOff = {
        std::clamp(localPos.x - logicalBox.x, 0.5, std::max(0.5, logicalBox.w - 14.0)),
        std::clamp(localPos.y - logicalBox.y, 0.5, std::max(0.5, logicalBox.h - 18.0))
    };

    float press = std::clamp(g_spring.pos, -0.25f, 1.25f);
    float monScale = std::max(0.5f, pMonitor->m_scale);
    CBox scaledBox = {
        logicalBox.x * monScale,
        logicalBox.y * monScale,
        logicalBox.w * monScale,
        logicalBox.h * monScale
    };

    targetPass->add(makeUnique<CGlassCursorPassElement>(
        logicalBox,
        scaledBox,
        std::move(clipDamage),
        hsOff,
        monScale,
        press,
        forceRender
    ));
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
            if (g_pHyprRenderer && g_lastDamagedGlobalBox.has_value()) {
                g_pHyprRenderer->damageBox(g_lastDamagedGlobalBox.value(), false);
            }
            damageAllMonitorCursors();
        }
    );

    g_mouseMoveListener = Event::bus()->m_events.input.mouse.move.listen(
        [](Vector2D, Event::SCallbackInfo&) {
            if (g_pHyprRenderer && g_lastDamagedGlobalBox.has_value()) {
                g_pHyprRenderer->damageBox(g_lastDamagedGlobalBox.value(), true);
            }
        }
    );

    if (Pointer::mgr()) {
        Pointer::mgr()->lockSoftwareAll();
        damageAllMonitorCursors();
    }

    return {"rivet-glass-cursor", "Real-time refracting Liquid Glass cursor with spring click animation", "Rivet", "0.2.0"};
}

APICALL EXPORT void PLUGIN_EXIT() {
    g_mouseButtonListener.reset();
    g_mouseMoveListener.reset();
    if (g_pHyprRenderer && g_lastDamagedGlobalBox.has_value()) {
        g_pHyprRenderer->damageBox(g_lastDamagedGlobalBox.value(), false);
    }
    g_lastDamagedGlobalBox.reset();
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
