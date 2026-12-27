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

void main() {
    vec2 localPx = qt_TexCoord0 * boxSize;
    float m = sampleMask(localPx, boxSize);

    // 1) Silky 2-ring Gaussian floating 3D glass shadow (+3.5, +10.0 ambient + +1.5, +4.0 near)
    vec2 pAmb = localPx - vec2(3.5, 10.0);
    float shAmb = sampleMask(pAmb, boxSize) * 0.16;
    shAmb += (sampleMask(pAmb + vec2( 2.6,  2.6), boxSize)
            + sampleMask(pAmb + vec2(-2.6,  2.6), boxSize)
            + sampleMask(pAmb + vec2( 2.6, -2.6), boxSize)
            + sampleMask(pAmb + vec2(-2.6, -2.6), boxSize)) * 0.09;
    shAmb += (sampleMask(pAmb + vec2( 6.0,  0.0), boxSize)
            + sampleMask(pAmb + vec2(-6.0,  0.0), boxSize)
            + sampleMask(pAmb + vec2( 0.0,  6.0), boxSize)
            + sampleMask(pAmb + vec2( 0.0, -6.0), boxSize)
            + sampleMask(pAmb + vec2( 4.3,  4.3), boxSize)
            + sampleMask(pAmb + vec2(-4.3,  4.3), boxSize)
            + sampleMask(pAmb + vec2( 4.3, -4.3), boxSize)
            + sampleMask(pAmb + vec2(-4.3, -4.3), boxSize)) * 0.06;

    vec2 pNear = localPx - vec2(1.5, 4.0);
    float shNear = sampleMask(pNear, boxSize) * 0.28
                 + (sampleMask(pNear + vec2( 2.4,  0.0), boxSize)
                  + sampleMask(pNear + vec2(-2.4,  0.0), boxSize)
                  + sampleMask(pNear + vec2( 0.0,  2.4), boxSize)
                  + sampleMask(pNear + vec2( 0.0, -2.4), boxSize)) * 0.18;

    float sh = clamp(shAmb * 0.24 + shNear * 0.14, 0.0, 0.34);

    if (m <= 0.001) {
        fragColor = vec4(0.0, 0.0, 0.0, sh * qt_Opacity);
        return;
    }

    // 2) 3-ring radial SDF probe for butter-smooth antialiased outward normal & bevel depth
    vec2 grad = vec2(0.0);
    float covRim = 0.0;
    float covMid = 0.0;
    float covWide = 0.0;

    for (int i = 0; i < 8; ++i) {
        float ang = float(i) * 0.78539816339;
        vec2 dir = vec2(cos(ang), sin(ang));
        float aRim  = sampleMask(localPx + dir * 1.60, boxSize);
        float aMid  = sampleMask(localPx + dir * 3.80, boxSize);
        float aWide = sampleMask(localPx + dir * 7.50, boxSize);
        covRim  += aRim  * 0.125;
        covMid  += aMid  * 0.125;
        covWide += aWide * 0.125;
        float wOut = (1.0 - aRim) * 0.45 + (1.0 - aMid) * 0.35 + (1.0 - aWide) * 0.20;
        grad += dir * wOut;
    }

    vec2 n = grad / max(length(grad), 1e-4);

    float bevelT = smoothstep(0.995, 0.45, 0.30 * covRim + 0.45 * covMid + 0.25 * covWide);
    // Soft wider rim roll-off (never a harsh 1px chalk outline)
    float rimSoft = smoothstep(0.99, 0.46, covRim) * smoothstep(0.08, 0.82, m);

    // 3) True WWDC25 curved-edge optical refraction at exact 1:1 screen coordinates (zero bg shift)
    vec2 srcSize = boxSize + vec2(bgPad * 2.0);
    vec2 basePx = localPx + vec2(bgPad);
    float rm = (bevelT * bevelT * (0.24 + 0.76 * pow(bevelT, 1.6))) * 30.0;

    vec2 uvR = clamp((basePx - n * rm * 0.975) / srcSize, vec2(0.001), vec2(0.999));
    vec2 uvG = clamp((basePx - n * rm * 1.000) / srcSize, vec2(0.001), vec2(0.999));
    vec2 uvB = clamp((basePx - n * rm * 1.025) / srcSize, vec2(0.001), vec2(0.999));

    vec3 col;
    col.r = texture(bgTex, uvR).r;
    col.g = texture(bgTex, uvG).g;
    col.b = texture(bgTex, uvB).b;

    vec2 lightDir1 = normalize(vec2(-0.64, -0.77));
    vec2 lightDir2 = normalize(vec2(0.60, 0.80));
    float ndl1 = max(dot(n, lightDir1), 0.0);
    float ndl2 = max(dot(n, lightDir2), 0.0);

    // 4) Rich 3D bottom-right internal glass volume depth
    float volT = smoothstep(0.995, 0.45, covWide);
    float innerShade = 1.0 - (0.03 + 0.16 * pow(ndl2, 1.25)) * volT * (1.0 - rimSoft * 0.7);
    col *= innerShade;

    // 5) Subtle adaptive crystal reflection (transparent dark crystal on dark bg, crystal-clear on light)
    float bgLum = dot(col, vec3(0.299, 0.587, 0.114));
    float lift = 0.02 + 0.12 * pow(1.0 - bgLum, 2.0);
    col = mix(col, vec3(1.0), lift);

    // 6) Silky 3D top-left dome catchlight + soft translucent Fresnel crystal rim
    float domeCatch = pow(ndl1, 2.2) * smoothstep(0.99, 0.50, covMid) * 0.15;
    float anisoRim = rimSoft * (0.06 + 0.36 * pow(ndl1, 1.6) + 0.24 * pow(ndl2, 1.85));
    float specMix = min(0.44, anisoRim + domeCatch);
    col = mix(col, vec3(1.0), specMix);

    col = clamp(col, 0.0, 1.0);
    // Porter-Duff glass OVER floating shadow (shadow NEVER bleeds through glass interior!)
    float outAlpha = (m + sh * (1.0 - m)) * qt_Opacity;
    fragColor = vec4(col * (m * qt_Opacity), outAlpha);
}
