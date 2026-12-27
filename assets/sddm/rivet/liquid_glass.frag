#version 440

layout(location = 0) in vec2 qt_TexCoord0;
layout(location = 0) out vec4 fragColor;

layout(std140, binding = 0) uniform buf {
    mat4 qt_Matrix;
    float qt_Opacity;
    vec2 boxSize;
    float radius;
    float bevelWidth;
    float isError;
};

layout(binding = 1) uniform sampler2D source;

// Exact signed distance function for a rounded rectangle centered at origin.
float sdRoundedBox(vec2 p, vec2 b, float r) {
    vec2 q = abs(p) - b + vec2(r);
    return min(max(q.x, q.y), 0.0) + length(max(q, 0.0)) - r;
}

// Analytical outward normal of the rounded rectangle SDF.
vec2 sdRoundedBoxNormal(vec2 p, vec2 b, float r) {
    vec2 s = sign(p);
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

void main() {
    vec2 uv = qt_TexCoord0;
    vec2 halfSize = boxSize * 0.5;
    vec2 p = (uv - 0.5) * boxSize;
    float r = min(radius, min(halfSize.x, halfSize.y));

    float d = sdRoundedBox(p, halfSize, r);
    // Smooth antialiased capsule alpha
    float mask = clamp(0.5 - d, 0.0, 1.0);
    if (mask <= 0.001) {
        fragColor = vec4(0.0);
        return;
    }

    float edgeDist = max(-d, 0.0);
    vec2 n = sdRoundedBoxNormal(p, halfSize, r);

    // Flat crystal-clear center (t = 0) -> steep convex glass bevel shoulder at rim (t -> 1)
    float t = clamp(1.0 - edgeDist / max(bevelWidth, 1.0), 0.0, 1.0);
    float slope = t * t * (3.0 - 2.0 * t);
    float curve = pow(t, 2.2);

    // Physical Snell's Law inward edge refraction with subtle RGB chromatic dispersion
    float maxDisp = bevelWidth * 0.85;
    vec2 dispUV = (n * curve * maxDisp) / boxSize;

    vec2 uvR = clamp(uv - dispUV * 1.06, vec2(0.001), vec2(0.999));
    vec2 uvG = clamp(uv - dispUV * 1.00, vec2(0.001), vec2(0.999));
    vec2 uvB = clamp(uv - dispUV * 0.94, vec2(0.001), vec2(0.999));

    vec3 refracted;
    refracted.r = texture(source, uvR).r;
    refracted.g = texture(source, uvG).g;
    refracted.b = texture(source, uvB).b;

    // Gentle crystal optical clarity (almost zero fog in center, subtle depth along underside)
    vec2 lightDir1 = normalize(vec2(-0.62, -0.78));
    vec2 lightDir2 = normalize(vec2(0.58, 0.81));

    float ndl1 = max(dot(n, lightDir1), 0.0);
    float ndl2 = max(dot(n, lightDir2), 0.0);

    // Soft internal volume shadow along bottom-right curved bevel (3D thickness)
    float innerShade = ndl2 * slope * 0.16;
    vec3 col = refracted * (1.0 - innerShade);

    // Subtle luminous glass body lift (keeps crystal bright without turning milky)
    col = mix(col, vec3(1.0), 0.045 + slope * 0.06);

    // Crisp WWDC25 directional specular highlights along top-left & bottom-right curved rims
    float spec1 = pow(ndl1, 2.6) * pow(t, 2.4) * 0.92;
    float spec2 = pow(ndl2, 3.2) * pow(t, 2.8) * 0.52;
    float fresnel = pow(t, 5.0) * 0.56;
    float edgeLine = smoothstep(1.6, 0.0, edgeDist) * (0.28 + 0.62 * ndl1 + 0.34 * ndl2);

    vec3 specColor = isError > 0.5 ? vec3(1.0, 0.36, 0.32) : vec3(1.0);
    col += specColor * (spec1 + spec2 + fresnel * 0.45 + edgeLine * 0.72);

    // Slight top meniscus glaze
    float topGlaze = smoothstep(0.45, 0.0, uv.y) * 0.07;
    col += vec3(1.0) * topGlaze;

    col = clamp(col, 0.0, 1.0);
    float outAlpha = mask * qt_Opacity;
    fragColor = vec4(col * outAlpha, outAlpha);
}
