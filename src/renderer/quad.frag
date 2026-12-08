in vec2 texCoord;
flat in vec4 tint;
flat in float paint;
uniform sampler2D atlas;
out vec4 fragColor;

void main() {
    if (paint == 0.) {
        fragColor = tint;
    } else {
        vec4 texel = texture(atlas, texCoord);
        fragColor = paint == 1. ? tint * texel.a : texel;
    }
}
