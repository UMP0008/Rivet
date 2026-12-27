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

    // Flat crystal-clear center (t = 0) -> curved convex glass lens bevel at rim (t -> 1)
    float t = clamp(1.0 - edgeDist / max(bevelWidth, 1.0), 0.0, 1.0);
    float slope = t * t * (3.0 - 2.0 * t);
    float curve = pow(t, 2.0);

    // Physical Snell's Law inward edge refraction with subtle RGB chromatic dispersion
    float maxDisp = bevelWidth * 1.05;
    vec2 dispUV = (n * curve * maxDisp) / boxSize;

    vec2 uvR = clamp(uv - dispUV * 1.04, vec2(0.001), vec2(0.999));
    vec2 uvG = clamp(uv - dispUV * 1.00, vec2(0.001), vec2(0.999));
    vec2 uvB = clamp(uv - dispUV * 0.96, vec2(0.001), vec2(0.999));

    vec3 refracted;
    refracted.r = texture(source, uvR).r;
    refracted.g = texture(source, uvG).g;
    refracted.b = texture(source, uvB).b;

    // Pure clear optical glass: zero milky fog, zero thick border glow.
    // Only subtle 3D thickness shading + a razor-thin 1px specular glass edge.
    vec2 lightDir1 = normalize(vec2(-0.62, -0.78));
    vec2 lightDir2 = normalize(vec2(0.58, 0.81));

    float ndl1 = max(dot(n, lightDir1), 0.0);
    float ndl2 = max(dot(n, lightDir2), 0.0);

    // Subtle internal volume shadow along bottom-right underside for 3D depth
    float innerShade = ndl2 * slope * 0.12;
    vec3 col = refracted * (1.0 - innerShade);

    // Razor-thin specular hairline strictly at the physical outer 1-2px glass rim
    float spec1 = pow(ndl1, 4.0) * pow(t, 6.0) * 0.22;
    float spec2 = pow(ndl2, 4.5) * pow(t, 7.0) * 0.14;
    float edgeLine = smoothstep(1.1, 0.0, edgeDist) * (0.08 + 0.22 * ndl1 + 0.12 * ndl2);

    vec3 specColor = isError > 0.5 ? vec3(1.0, 0.36, 0.32) : vec3(1.0);
    col += specColor * (spec1 + spec2 + edgeLine);

    col = clamp(col, 0.0, 1.0);
    float outAlpha = mask * qt_Opacity;
    fragColor = vec4(col * outAlpha, outAlpha);
}
