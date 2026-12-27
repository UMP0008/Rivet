#version 440

layout(location = 0) in vec2 qt_TexCoord0;
layout(location = 0) out vec4 fragColor;

layout(std140, binding = 0) uniform buf {
    mat4 qt_Matrix;
    float qt_Opacity;
    float sourcePad;
    vec2 boxSize;
    float shadowPad;
    float radius;
    float bevelWidth;
    float maxThrow;
    float volWidth;
    float isError;
};

layout(binding = 1) uniform sampler2D source;

float sdRoundedBox(vec2 p, vec2 b, float r) {
    vec2 q = abs(p) - b + vec2(r);
    return min(max(q.x, q.y), 0.0) + length(max(q, 0.0)) - r;
}

vec2 sdRoundedBoxNormal(vec2 p, vec2 b, float r) {
    vec2 s = vec2(p.x < 0.0 ? -1.0 : 1.0, p.y < 0.0 ? -1.0 : 1.0);
    vec2 q = abs(p) - b + vec2(r);
    vec2 g;
    if (q.x > 0.0 || q.y > 0.0) {
        vec2 o = max(q, vec2(0.0));
        g = o / max(length(o), 1e-6);
    } else if (q.x > q.y) {
        g = vec2(1.0, 0.0);
    } else {
        g = vec2(0.0, 1.0);
    }
    return g * s;
}

float throwAt(float ed, float bw, float mThrow) {
    float ts = clamp(1.0 - max(ed, 0.0) / bw, 0.0, 1.0);
    return (ts * ts * (0.22 + 0.78 * pow(ts, 1.8))) * mThrow;
}

void main() {
    vec2 totalSize = boxSize + vec2(shadowPad * 2.0);
    vec2 localPx = qt_TexCoord0 * totalSize - vec2(shadowPad);
    vec2 halfSize = boxSize * 0.5;
    vec2 p = localPx - halfSize;
    float r = min(radius, min(halfSize.x, halfSize.y));

    // Floating-just-over-surface 2-layer 3D glass shadow + subtle translucent bottom caustic pool
    float dAmb = sdRoundedBox(p - vec2(3.5, 10.0), halfSize, r);
    float dNear = sdRoundedBox(p - vec2(1.5, 4.0), halfSize, r);
    float shAmb = smoothstep(22.0, -6.0, dAmb) * 0.19;
    float shNear = smoothstep(7.5, -2.5, dNear) * 0.11;
    float sh = clamp(shAmb + shNear, 0.0, 0.28);

    float dCaustic = sdRoundedBox(p - vec2(1.0, 5.5), halfSize, r);
    float causticZone = smoothstep(10.0, 0.5, abs(dCaustic + 1.5))
                      * smoothstep(-2.0, 8.0, p.y - halfSize.y + 6.0);
    float causticLift = causticZone * 0.085;

    // Premultiplied caustic OVER shadow
    float bgA = causticLift + sh * (1.0 - causticLift);
    vec3 bgRGB = vec3(causticLift);

    // True 4x RGSS supersampling for silky capsule coverage & soft Fresnel rim (zero stair-stepping)
    float d = sdRoundedBox(p, halfSize, r);
    float mask = 0.0;
    float rimBandAA = 0.0;
    vec2 rgss0 = vec2(-0.125, -0.375);
    vec2 rgss1 = vec2( 0.375, -0.125);
    vec2 rgss2 = vec2(-0.375,  0.125);
    vec2 rgss3 = vec2( 0.125,  0.375);

    float d0 = sdRoundedBox(p + rgss0, halfSize, r);
    float d1 = sdRoundedBox(p + rgss1, halfSize, r);
    float d2 = sdRoundedBox(p + rgss2, halfSize, r);
    float d3 = sdRoundedBox(p + rgss3, halfSize, r);

    mask += 0.25 * smoothstep(0.65, -0.65, d0);
    mask += 0.25 * smoothstep(0.65, -0.65, d1);
    mask += 0.25 * smoothstep(0.65, -0.65, d2);
    mask += 0.25 * smoothstep(0.65, -0.65, d3);

    if (mask <= 0.001) {
        fragColor = vec4(bgRGB * qt_Opacity, bgA * qt_Opacity);
        return;
    }

    rimBandAA += 0.25 * smoothstep(-0.2, 1.0, -d0) * smoothstep(2.9, 1.0, -d0);
    rimBandAA += 0.25 * smoothstep(-0.2, 1.0, -d1) * smoothstep(2.9, 1.0, -d1);
    rimBandAA += 0.25 * smoothstep(-0.2, 1.0, -d2) * smoothstep(2.9, 1.0, -d2);
    rimBandAA += 0.25 * smoothstep(-0.2, 1.0, -d3) * smoothstep(2.9, 1.0, -d3);

    float edgeDist = max(-d, 0.0);
    vec2 n = sdRoundedBoxNormal(p, halfSize, r);

    float bw = max(bevelWidth, 1.0);
    float t = clamp(1.0 - edgeDist / bw, 0.0, 1.0);

    vec2 srcSize = boxSize + vec2(sourcePad * 2.0);
    vec2 basePx = localPx + vec2(sourcePad);

    // 3-tap radial supersampled narrow-bevel high-throw refraction
    vec3 col;
    if (t > 0.001) {
        col = vec3(0.0);
        float offs[3] = float[3](-0.36, 0.0, 0.36);
        float wts[3] = float[3](0.25, 0.50, 0.25);
        for (int i = 0; i < 3; ++i) {
            float rm = throwAt(edgeDist + offs[i], bw, maxThrow);
            vec2 uvR = clamp((basePx - n * rm * 0.975) / srcSize, vec2(0.001), vec2(0.999));
            vec2 uvG = clamp((basePx - n * rm * 1.000) / srcSize, vec2(0.001), vec2(0.999));
            vec2 uvB = clamp((basePx - n * rm * 1.025) / srcSize, vec2(0.001), vec2(0.999));
            col.r += wts[i] * texture(source, uvR).r;
            col.g += wts[i] * texture(source, uvG).g;
            col.b += wts[i] * texture(source, uvB).b;
        }
    } else {
        vec2 uv0 = clamp(basePx / srcSize, vec2(0.001), vec2(0.999));
        col = texture(source, uv0).rgb;
    }

    vec2 lightDir1 = normalize(vec2(-0.64, -0.77));
    vec2 lightDir2 = normalize(vec2(0.60, 0.80));
    float ndl1 = max(dot(n, lightDir1), 0.0);
    float ndl2 = max(dot(n, lightDir2), 0.0);

    // 1) Rich 3D internal glass volume depth on bottom-right dome
    float vt = clamp(1.0 - edgeDist / max(volWidth, 1.0), 0.0, 1.0);
    float vSlope = vt * vt * (3.0 - 2.0 * vt);
    float innerBand = smoothstep(0.9, 3.2, edgeDist);
    float innerShade = 1.0 - (0.025 + 0.16 * pow(ndl2, 1.25)) * vSlope * innerBand;
    col *= innerShade;

    // 2) Silky, soft translucent Apple glass rim (zero harsh white wire, zero dark muddy rim)
    if (isError > 0.5) {
        col = mix(col, vec3(1.0, 0.36, 0.32), rimBandAA * 0.68);
    } else {
        float anisoRim = rimBandAA * (0.48 * pow(ndl1, 1.65) + 0.36 * pow(ndl2, 1.95));
        float cornerKiss = pow(ndl1, 5.0) * pow(t, 2.2) * 0.14;
        float domeCatch = pow(ndl1, 2.6) * smoothstep(7.5, 1.2, edgeDist) * smoothstep(0.0, 1.4, edgeDist) * 0.13;
        float specMix = min(0.56, anisoRim + cornerKiss + domeCatch);
        col = mix(col, vec3(1.0), specMix);
    }

    col = clamp(col, 0.0, 1.0);
    // Exact premultiplied Porter-Duff: glass OVER (caustic OVER shadow)
    vec3 finalRGB = (col * mask + bgRGB * (1.0 - mask)) * qt_Opacity;
    float finalA = (mask + bgA * (1.0 - mask)) * qt_Opacity;
    fragColor = vec4(finalRGB, finalA);
}
