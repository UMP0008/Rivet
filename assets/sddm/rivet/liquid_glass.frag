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

    // Smooth cubic-feathered 3D drop shadow offset down-right (+2.5, +7.0)
    float dAmb = sdRoundedBox(p - vec2(2.5, 7.0), halfSize, r);
    float uSh = clamp(1.0 - max(dAmb + 4.0, 0.0) / 22.0, 0.0, 1.0);
    float sh = (uSh * uSh * (3.0 - 2.0 * uSh)) * 0.16;

    float d = sdRoundedBox(p, halfSize, r);
    float mask = clamp(0.5 - d, 0.0, 1.0);
    if (mask <= 0.001) {
        fragColor = vec4(0.0, 0.0, 0.0, sh * qt_Opacity);
        return;
    }

    float edgeDist = max(-d, 0.0);
    vec2 n = sdRoundedBoxNormal(p, halfSize, r);

    float bw = max(bevelWidth, 1.0);
    float t = clamp(1.0 - edgeDist / bw, 0.0, 1.0);

    vec2 srcSize = boxSize + vec2(sourcePad * 2.0);
    vec2 basePx = localPx + vec2(sourcePad);

    // 3-tap radial supersampled narrow-bevel high-throw refraction (WWDC25 optical meniscus)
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

    // 1) Smooth 3D internal glass volume depth on bottom-right dome
    float vt = clamp(1.0 - edgeDist / max(volWidth, 1.0), 0.0, 1.0);
    float vSlope = vt * vt * (3.0 - 2.0 * vt);
    float innerBand = clamp((edgeDist - 0.9) / 2.2, 0.0, 1.0);
    float innerShade = 1.0 - (0.15 * pow(ndl2, 1.3)) * vSlope * innerBand;
    col *= innerShade;

    // 2) Anisotropic razor-thin 1.35px Fresnel rim + localized top-left corner specular kiss
    if (isError > 0.5) {
        float errRim = smoothstep(1.6, 0.0, edgeDist) * 0.76;
        col = mix(col, vec3(1.0, 0.36, 0.32), errRim);
    } else {
        float rimBand = smoothstep(1.35, 0.0, edgeDist);
        float anisoRim = rimBand * (0.84 * pow(ndl1, 1.7) + 0.64 * pow(ndl2, 2.1));
        float cornerKiss = pow(ndl1, 5.5) * pow(t, 2.2) * 0.28;
        float darkRim = rimBand * max(0.0, 1.0 - 2.2 * (ndl1 + ndl2)) * 0.14;
        col *= (1.0 - darkRim);

        float specMix = min(0.88, anisoRim + cornerKiss);
        col = mix(col, vec3(1.0), specMix);
    }

    col = clamp(col, 0.0, 1.0);
    float outAlpha = (mask + sh * (1.0 - mask)) * qt_Opacity;
    fragColor = vec4(col * (mask * qt_Opacity), outAlpha);
}
