#version 440

layout(location = 0) in vec2 qt_TexCoord0;
layout(location = 0) out vec4 fragColor;

layout(std140, binding = 0) uniform buf {
    mat4 qt_Matrix;
    float qt_Opacity;
    float bgPad;
    vec2 boxSize;
};

layout(binding = 1) uniform sampler2D maskTex;
layout(binding = 2) uniform sampler2D bgTex;

float sampleMask(vec2 px, vec2 sz) {
    vec2 uv = px / sz;
    if (uv.x < 0.0 || uv.x > 1.0 || uv.y < 0.0 || uv.y > 1.0) {
        return 0.0;
    }
    return texture(maskTex, uv).a;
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

void main() {
    vec2 localPx = qt_TexCoord0 * boxSize;
    // 4x RGSS subpixel alpha sampling on the 2x-supersampled glyph mask for razor-sharp edges
    float m = 0.25 * (
        sampleMask(localPx + vec2(-0.125, -0.375), boxSize) +
        sampleMask(localPx + vec2( 0.375, -0.125), boxSize) +
        sampleMask(localPx + vec2(-0.375,  0.125), boxSize) +
        sampleMask(localPx + vec2( 0.125,  0.375), boxSize)
    );

    // Whisper-soft ambient shadow beneath digits (zero muddy smudge)
    vec2 pAmb = localPx - vec2(0.5, 4.0);
    float sh = sampleMask(pAmb, boxSize) * 0.11
             + (sampleMask(pAmb + vec2(2.8, 0.0), boxSize)
              + sampleMask(pAmb + vec2(-2.8, 0.0), boxSize)
              + sampleMask(pAmb + vec2(0.0, 2.8), boxSize)
              + sampleMask(pAmb + vec2(0.0, -2.8), boxSize)) * 0.04;
    sh = clamp(sh, 0.0, 0.19);

    if (m <= 0.002) {
        fragColor = vec4(0.0, 0.0, 0.0, sh * qt_Opacity);
        return;
    }

    // 16-tap smooth radial normal & curvature estimation (eliminates octagonal banding on curves)
    vec2 grad = vec2(0.0);
    float covRim = 0.0;
    float covMid = 0.0;
    float covWide = 0.0;
    const float inv16 = 0.0625;
    for (int i = 0; i < 16; ++i) {
        float ang = float(i) * 0.3926990817;
        vec2 dir = vec2(cos(ang), sin(ang));
        float aRim  = sampleMask(localPx + dir * 1.45, boxSize);
        float aMid  = sampleMask(localPx + dir * 3.60, boxSize);
        float aWide = sampleMask(localPx + dir * 7.40, boxSize);
        covRim  += aRim  * inv16;
        covMid  += aMid  * inv16;
        covWide += aWide * inv16;
        float wOut = (1.0 - aRim) * 0.48 + (1.0 - aMid) * 0.34 + (1.0 - aWide) * 0.18;
        grad += dir * wOut;
    }
    float gLen = length(grad);
    vec2 n = gLen > 1e-4 ? (grad / gLen) : vec2(0.0, -1.0);

    float uRim = smoothstep(0.992, 0.40, 0.34 * covRim + 0.44 * covMid + 0.22 * covWide);
    float uSm = uRim * uRim * (3.0 - 2.0 * uRim);
    float sinRim = pow(uSm, 0.78) * 0.945;
    float cosT1 = sqrt(max(1.0 - sinRim * sinRim, 0.0));
    float bevelPx = 9.5;
    float zU = bevelPx * sqrt(max(1.0 - pow(uRim * 0.945, 2.0), 0.0));
    float pathLen = zU + 9.0;
    float iorBase = 1.50;

    // Exact Snell's Law curved border refraction + subtle Cauchy RGB dispersion
    float rmR = snellDisplacement(sinRim, iorBase - 0.015, pathLen);
    float rmG = snellDisplacement(sinRim, iorBase, pathLen);
    float rmB = snellDisplacement(sinRim, iorBase + 0.020, pathLen);

    vec2 srcSize = boxSize + vec2(bgPad * 2.0);
    vec2 basePx = localPx + vec2(bgPad);
    vec3 col;
    col.r = texture(bgTex, clamp((basePx - n * rmR) / srcSize, vec2(0.001), vec2(0.999))).r;
    col.g = texture(bgTex, clamp((basePx - n * rmG) / srcSize, vec2(0.001), vec2(0.999))).g;
    col.b = texture(bgTex, clamp((basePx - n * rmB) / srcSize, vec2(0.001), vec2(0.999))).b;

    vec2 lightDir1 = normalize(vec2(-0.56, -0.83));
    vec2 lightDir2 = normalize(vec2(0.54, 0.84));
    float ndl1 = max(dot(n, lightDir1), 0.0);
    float ndl2 = max(dot(n, lightDir2), 0.0);

    // Subtle 3D internal curved-shell depth
    col *= 1.0 - (0.025 + 0.13 * pow(ndl2, 1.3)) * uSm;

    // Adaptive clear-glass legibility lift so digits stay effortlessly legible on any wallpaper
    float bgLum = dot(col, vec3(0.299, 0.587, 0.114));
    float lift = 0.045 + 0.13 * pow(1.0 - bgLum, 1.85);
    col = mix(col, vec3(1.0), lift);

    // Inner-light TIR border illumination sampled radially inward inside each digit
    vec3 innerCol = vec3(0.0);
    float tir = computeTir(sinRim, iorBase) * smoothstep(0.0, 0.24, uRim);
    if (tir > 0.001) {
        float depths[3] = float[3](0.55, 1.15, 1.85);
        float wts[3] = float[3](0.50, 0.32, 0.18);
        for (int i = 0; i < 3; ++i) {
            vec2 sUV = clamp((basePx - n * (bevelPx * depths[i])) / srcSize, vec2(0.001), vec2(0.999));
            vec3 s = texture(bgTex, sUV).rgb;
            float lum = dot(s, vec3(0.2126, 0.7152, 0.0722));
            float sat = max(s.r, max(s.g, s.b)) - min(s.r, min(s.g, s.b));
            float energy = smoothstep(0.14, 0.85, lum + sat * 0.65);
            innerCol += s * (wts[i] * energy * 0.90);
        }
        vec3 pipe = clamp(innerCol * tir * 0.68, vec3(0.0), vec3(0.84));
        col = vec3(1.0) - (vec3(1.0) - col) * (vec3(1.0) - pipe);
    }

    // Crisp Schlick Fresnel grazing sheen + subtle external environmental reflection (~10-15%)
    float fresnel = schlickFresnel(cosT1, iorBase);
    float dirLight = 0.24 + 0.76 * pow(ndl1, 2.0) + 0.30 * pow(ndl2, 2.4);
    float rimZone = smoothstep(0.32, 1.0, uRim);

    vec3 envCol = vec3(1.0);
    if (rimZone > 0.01) {
        vec2 envUV1 = clamp((basePx + n * (bevelPx * 0.85)) / srcSize, vec2(0.001), vec2(0.999));
        vec2 envUV2 = clamp((basePx + n * (bevelPx * 1.65)) / srcSize, vec2(0.001), vec2(0.999));
        envCol = texture(bgTex, envUV1).rgb * 0.62 + texture(bgTex, envUV2).rgb * 0.38;
        float envDir = 0.58 + 0.42 * min(pow(ndl1, 1.4) + 0.35 * pow(ndl2, 1.8), 1.0);
        float envFresnel = 0.30 + 0.70 * pow(max(fresnel, 0.0), 0.55);
        float envMix = min(0.16, rimZone * rimZone * envFresnel * envDir * 0.15);
        col = clamp(mix(col, envCol, envMix), 0.0, 1.0);
    }

    float fMix = min(0.42, fresnel * rimZone * dirLight * 0.28);
    float inMax = max(innerCol.r, max(innerCol.g, innerCol.b));
    vec3 tint = inMax > 0.02
        ? mix(vec3(1.0), clamp(innerCol / inMax, 0.0, 1.0), clamp(inMax * 1.35, 0.0, 0.84))
        : vec3(1.0);
    if (rimZone > 0.01) {
        tint = mix(tint, envCol, 0.32);
    }
    col = clamp(mix(col, tint, fMix), 0.0, 1.0);

    float outAlpha = (m + sh * (1.0 - m)) * qt_Opacity;
    fragColor = vec4(col * (m * qt_Opacity), outAlpha);
}
