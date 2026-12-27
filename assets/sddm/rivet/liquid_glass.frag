#version 440

layout(location = 0) in vec2 qt_TexCoord0;
layout(location = 0) out vec4 fragColor;

layout(std140, binding = 0) uniform buf {
    mat4 qt_Matrix;
    float qt_Opacity;
    float sourcePad;
    vec2 boxSize;
    float radius;
    float bevelWidth;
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
    if (q.x > 0.0 && q.y > 0.0) {
        g = normalize(q);
    } else if (q.x > q.y) {
        g = vec2(1.0, 0.0);
    } else {
        g = vec2(0.0, 1.0);
    }
    return g * s;
}

vec2 snellOffset(vec2 n2d, float nHoriz, float nz, float ior, float opticalDepth) {
    float eta = 1.0 / ior;
    float cosI = nz;
    float cosT = sqrt(max(1e-4, 1.0 - eta * eta * (1.0 - cosI * cosI)));
    float kN = eta * cosI - cosT;
    vec2 tXY = kN * (n2d * nHoriz);
    float tZ = -eta + kN * nz;
    return (tXY / max(-tZ, 1e-4)) * opticalDepth;
}

void main() {
    vec2 localPx = qt_TexCoord0 * boxSize;
    vec2 halfSize = boxSize * 0.5;
    vec2 p = localPx - halfSize;
    float r = min(radius, min(halfSize.x, halfSize.y));

    float d = sdRoundedBox(p, halfSize, r);
    float mask = clamp(0.5 - d, 0.0, 1.0);
    if (mask <= 0.001) {
        fragColor = vec4(0.0);
        return;
    }

    float edgeDist = max(-d, 0.0);
    vec2 n = sdRoundedBoxNormal(p, halfSize, r);

    float bw = max(bevelWidth, 1.0);
    float u = clamp(edgeDist / bw, 0.0, 1.0);
    float uEff = 0.012 + 0.988 * u;
    float nz = sqrt(max(2.0 * uEff - uEff * uEff, 0.0));
    float nHoriz = 1.0 - uEff;
    float opticalDepth = bw * 0.92;

    vec2 srcSize = boxSize + vec2(sourcePad * 2.0);
    vec2 basePx = localPx + vec2(sourcePad);

    vec2 offR = snellOffset(n, nHoriz, nz, 1.512, opticalDepth);
    vec2 offG = snellOffset(n, nHoriz, nz, 1.522, opticalDepth);
    vec2 offB = snellOffset(n, nHoriz, nz, 1.532, opticalDepth);

    vec2 uvR = clamp((basePx + offR) / srcSize, vec2(0.001), vec2(0.999));
    vec2 uvG = clamp((basePx + offG) / srcSize, vec2(0.001), vec2(0.999));
    vec2 uvB = clamp((basePx + offB) / srcSize, vec2(0.001), vec2(0.999));

    vec3 col;
    col.r = texture(source, uvR).r;
    col.g = texture(source, uvG).g;
    col.b = texture(source, uvB).b;

    vec2 lightDir1 = normalize(vec2(-0.60, -0.80));
    vec2 lightDir2 = normalize(vec2(0.58, 0.81));
    float ndl1 = max(dot(n, lightDir1), 0.0);
    float ndl2 = max(dot(n, lightDir2), 0.0);

    float bevelT = 1.0 - u;
    float slope = bevelT * bevelT * (3.0 - 2.0 * bevelT);

    // 3D internal volume depth along bottom-right curved bevel
    float innerShade = 1.0 - (0.02 + 0.12 * ndl2) * slope;
    col *= innerShade;

    // Crisp 1.25px physical Fresnel rim + delicate top-left bevel sheen (mix-blended, zero glow)
    if (isError > 0.5) {
        float errRim = smoothstep(1.6, 0.0, edgeDist) * 0.72;
        col = mix(col, vec3(1.0, 0.36, 0.32), errRim);
    } else {
        float rimBand = smoothstep(1.25, 0.0, edgeDist);
        float rimMix = rimBand * (0.12 + 0.56 * pow(ndl1, 1.6) + 0.36 * pow(ndl2, 2.0));
        float shoulderSheen = pow(ndl1, 2.5) * pow(bevelT, 3.2) * 0.06;
        float specMix = min(0.76, rimMix + shoulderSheen);
        col = mix(col, vec3(1.0), specMix);
    }

    col = clamp(col, 0.0, 1.0);
    float outAlpha = mask * qt_Opacity;
    fragColor = vec4(col * outAlpha, outAlpha);
}
