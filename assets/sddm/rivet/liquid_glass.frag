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
    vec2 totalSize = boxSize + vec2(shadowPad * 2.0);
    vec2 localPx = qt_TexCoord0 * totalSize - vec2(shadowPad);
    vec2 halfSize = boxSize * 0.5;
    vec2 p = localPx - halfSize;
    float minHalf = max(min(halfSize.x, halfSize.y), 1.0);
    float r = min(radius, minHalf);

    // Soft floating elevation shadow outside the glass contour (zero painted border)
    float dSh = sdRoundedBox(p - vec2(0.0, 4.0), halfSize, r);
    float sh = dSh >= 0.0 && dSh < 14.0 ? pow(1.0 - dSh / 14.0, 2.2) * 0.22 : 0.0;

    // 4x RGSS supersampled AA edge coverage
    float d = sdRoundedBox(p, halfSize, r);
    float mask = 0.0;
    mask += 0.25 * smoothstep(0.65, -0.65, sdRoundedBox(p + vec2(-0.125, -0.375), halfSize, r));
    mask += 0.25 * smoothstep(0.65, -0.65, sdRoundedBox(p + vec2( 0.375, -0.125), halfSize, r));
    mask += 0.25 * smoothstep(0.65, -0.65, sdRoundedBox(p + vec2(-0.375,  0.125), halfSize, r));
    mask += 0.25 * smoothstep(0.65, -0.65, sdRoundedBox(p + vec2( 0.125,  0.375), halfSize, r));

    if (mask <= 0.001) {
        fragColor = vec4(0.0, 0.0, 0.0, sh * qt_Opacity);
        return;
    }

    float edgeDist = max(-d, 0.0);
    vec2 n = sdRoundedBoxNormal(p, halfSize, r);
    float bw = clamp(max(bevelWidth, 6.0), 4.0, minHalf * 0.78);
    float iorBase = 1.50;
    float iorR = iorBase - 0.015;
    float iorB = iorBase + 0.020;
    float liftPx = 14.0;

    // Gentle hollow-body dome displacement
    vec2 bp = p / max(halfSize, vec2(1.0));
    float bLen = min(length(bp), 1.0);
    float sinBody = bLen * 0.12;
    float bodyPath = bw * 0.38 + liftPx * 0.22;
    vec2 bDir = bLen > 1e-5 ? bp / bLen : vec2(0.0);

    // Curved front border Snell's Law refraction scaled by bevelWidth
    float u = clamp(1.0 - edgeDist / bw, 0.0, 1.0);
    float uSm = u * u * (3.0 - 2.0 * u);
    float sinRim = pow(uSm, 0.78) * 0.945;
    float zU = bw * sqrt(max(1.0 - pow(u * 0.945, 2.0), 0.0));
    float rimPath = zU + liftPx;

    vec2 offR = bDir * snellDisplacement(sinBody, iorR, bodyPath) * (1.0 - u) + n * snellDisplacement(sinRim, iorR, rimPath);
    vec2 offG = bDir * snellDisplacement(sinBody, iorBase, bodyPath) * (1.0 - u) + n * snellDisplacement(sinRim, iorBase, rimPath);
    vec2 offB = bDir * snellDisplacement(sinBody, iorB, bodyPath) * (1.0 - u) + n * snellDisplacement(sinRim, iorB, rimPath);

    vec2 srcSize = boxSize + vec2(sourcePad * 2.0);
    vec2 basePx = localPx + vec2(sourcePad);
    vec3 col;
    col.r = texture(source, clamp((basePx - offR) / srcSize, vec2(0.001), vec2(0.999))).r;
    col.g = texture(source, clamp((basePx - offG) / srcSize, vec2(0.001), vec2(0.999))).g;
    col.b = texture(source, clamp((basePx - offB) / srcSize, vec2(0.001), vec2(0.999))).b;

    // Whisper-light dark optical tint inside hollow cavity for crisp text contrast on bright wallpapers
    col = mix(col, vec3(0.03, 0.035, 0.055), 0.14);

    vec2 lightDir1 = normalize(vec2(-0.56, -0.83));
    vec2 lightDir2 = normalize(vec2(0.54, 0.84));
    float ndl1 = max(dot(n, lightDir1), 0.0);
    float ndl2 = max(dot(n, lightDir2), 0.0);

    // Subtle 3D internal volume depth along curved shell
    float uVol = clamp(1.0 - edgeDist / (bw * 1.15), 0.0, 1.0);
    col *= 1.0 - (0.025 + 0.10 * pow(ndl2, 1.25)) * uVol * uVol;

    // Inner-light TIR border illumination sampled radially inward into the hollow cavity
    vec3 innerCol = vec3(0.0);
    float tir = computeTir(sinRim, iorBase) * smoothstep(0.0, 0.22, u);
    if (tir > 0.001) {
        float depths[3] = float[3](0.55, 1.15, 1.85);
        float wts[3] = float[3](0.50, 0.32, 0.18);
        for (int i = 0; i < 3; ++i) {
            vec2 sUV = clamp((basePx - n * (bw * depths[i])) / srcSize, vec2(0.001), vec2(0.999));
            vec3 s = texture(source, sUV).rgb;
            float lum = dot(s, vec3(0.2126, 0.7152, 0.0722));
            float sat = max(s.r, max(s.g, s.b)) - min(s.r, min(s.g, s.b));
            float energy = smoothstep(0.14, 0.85, lum + sat * 0.65);
            innerCol += s * (wts[i] * energy * 0.92);
        }
        if (isError > 0.5) {
            innerCol += vec3(1.0, 0.28, 0.24) * 0.85;
        }
        vec3 pipe = clamp(innerCol * tir * 0.72, vec3(0.0), vec3(0.85));
        col = vec3(1.0) - (vec3(1.0) - col) * (vec3(1.0) - pipe);
    }

    // Physical Schlick Fresnel grazing sheen + subtle external environmental reflection
    // (~10-15% strictly on grazing rim) tinted by surrounding wallpaper & local inner light.
    float sinEff = sinBody * (1.0 - u) + sinRim * u;
    float cosT1 = sqrt(max(1.0 - sinEff * sinEff, 0.0));
    float fresnel = schlickFresnel(cosT1, iorBase);
    float dirLight = 0.26 + 0.74 * pow(ndl1, 1.9) + 0.30 * pow(ndl2, 2.3);
    float rimZone = smoothstep(0.32, 1.0, uVol);

    vec3 envCol = vec3(1.0);
    if (isError <= 0.5 && rimZone > 0.01) {
        vec2 envUV1 = clamp((basePx + n * (edgeDist + bw * 0.65)) / srcSize, vec2(0.001), vec2(0.999));
        vec2 envUV2 = clamp((basePx + n * (edgeDist + bw * 1.45)) / srcSize, vec2(0.001), vec2(0.999));
        envCol = texture(source, envUV1).rgb * 0.62 + texture(source, envUV2).rgb * 0.38;
        float envDir = 0.58 + 0.42 * min(pow(ndl1, 1.4) + 0.35 * pow(ndl2, 1.8), 1.0);
        float envFresnel = 0.30 + 0.70 * pow(max(fresnel, 0.0), 0.55);
        float envMix = min(0.18, rimZone * rimZone * envFresnel * envDir * 0.16);
        col = clamp(mix(col, envCol, envMix), 0.0, 1.0);
    }

    float fMix = isError > 0.5 ? min(0.42, rimZone * 0.42) : min(0.36, fresnel * rimZone * dirLight * 0.24);
    float inMax = max(innerCol.r, max(innerCol.g, innerCol.b));
    vec3 tint = (isError > 0.5)
        ? vec3(1.0, 0.36, 0.32)
        : (inMax > 0.02 ? mix(vec3(1.0), clamp(innerCol / inMax, 0.0, 1.0), clamp(inMax * 1.4, 0.0, 0.86)) : vec3(1.0));
    if (isError <= 0.5 && rimZone > 0.01) {
        tint = mix(tint, envCol, 0.35);
    }
    col = clamp(mix(col, tint, fMix), 0.0, 1.0);

    vec3 finalRGB = col * mask * qt_Opacity;
    float finalA = (mask + sh * (1.0 - mask)) * qt_Opacity;
    fragColor = vec4(finalRGB, finalA);
}
