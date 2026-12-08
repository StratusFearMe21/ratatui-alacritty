layout(location = 0) in vec2 corner;
layout(location = 1) in vec4 rect;
layout(location = 2) in vec4 uv;
layout(location = 3) in vec4 color;
layout(location = 4) in float kind;
uniform vec2 surfaceSize;
out vec2 texCoord;
flat out vec4 tint;
flat out float paint;

void main() {
    vec2 pixel = rect.xy + corner * rect.zw;
    gl_Position = vec4(pixel / surfaceSize * vec2(2., -2.) + vec2(-1., 1.), 0., 1.);
    texCoord = uv.xy + corner * uv.zw;
    tint = color;
    paint = kind;
}
