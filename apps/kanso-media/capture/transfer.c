// Convert on the source GPU. Each invocation writes two rows of four Y
// samples and one row of two interleaved UV pairs, all limited-range BT.709.
#include "transfer.h"
#include <err.h>

static const char *shader =
    "#version 430\n"
    "layout(local_size_x=16, local_size_y=8) in;\n"
    "layout(binding=0) uniform sampler2D src;\n"
    "layout(location=0) uniform ivec2 size;\n"
    "layout(location=1) uniform vec4 rect;\n"
    "layout(std430, binding=0) writeonly buffer Pixels { uint data[]; };\n"
    "vec3 pixel(ivec2 p) {\n"
    "  vec2 uv=(vec2(p)+0.5-rect.xy)/rect.zw;\n"
    "  if(any(lessThan(uv,vec2(0))) || any(greaterThanEqual(uv,vec2(1)))) return vec3(0);\n"
    "  return textureLod(src, uv, 0.0).rgb;\n"
    "}\n"
    "float luma(vec3 c) { return dot(c,vec3(.2126,.7152,.0722)); }\n"
    "vec2 chroma(vec3 c) { return (c.br-luma(c))*vec2(112./.9278,112./.7874); }\n"
    "void main() {\n"
    "  ivec2 p=ivec2(gl_GlobalInvocationID.xy)*ivec2(4,2);\n"
    "  if(any(greaterThanEqual(p,size))) return;\n"
    "  vec3 sum[2]=vec3[2](vec3(0),vec3(0));\n"
    "  for(int row=0;row<2;row++) {\n"
    "    vec4 y;\n"
    "    for(int i=0;i<4;i++){\n"
    "      vec3 c=pixel(p+ivec2(i,row));\n"
    "      sum[i/2]+=c; y[i]=luma(c);\n"
    "    }\n"
    "    data[((p.y+row)*size.x+p.x)/4]=packUnorm4x8((16.+219.*y)/255.);\n"
    "  }\n"
    "  vec4 uv=vec4(chroma(sum[0]*.25),chroma(sum[1]*.25));\n"
    "  data[((size.y+p.y/2)*size.x+p.x)/4]=packUnorm4x8((128.+uv)/255.);\n"
    "}\n";

static int width, height;
static GLuint program, packed;
static struct slot {
    GLuint buffer;
    uint8_t *mapping;
    GLsync done;
} slots[TRANSFER_SLOTS];

static GLsizeiptr bytes(void) {
    return (GLsizeiptr)width * height * 3 / 2;
}

bool transfer_init(int w, int h) {
    if (epoxy_gl_version() < 44 || w % 4 || h % 2) return false;
    width = w;
    height = h;
    GLuint cs = glCreateShader(GL_COMPUTE_SHADER);
    glShaderSource(cs, 1, &shader, NULL);
    glCompileShader(cs);
    program = glCreateProgram();
    glAttachShader(program, cs);
    glLinkProgram(program);
    glDeleteShader(cs);
    GLint linked = 0;
    glGetProgramiv(program, GL_LINK_STATUS, &linked);
    if (!linked) return false;
    glUseProgram(program);
    glUniform2i(0, width, height);
    glGenBuffers(1, &packed);
    glBindBufferBase(GL_SHADER_STORAGE_BUFFER, 0, packed);
    glBufferStorage(GL_SHADER_STORAGE_BUFFER, bytes(), NULL, 0);
    glBindBuffer(GL_COPY_READ_BUFFER, packed);
    GLbitfield flags = GL_MAP_READ_BIT | GL_MAP_PERSISTENT_BIT | GL_MAP_COHERENT_BIT;
    for (unsigned i = 0; i < TRANSFER_SLOTS; i++) {
        struct slot *s = &slots[i];
        glGenBuffers(1, &s->buffer);
        glBindBuffer(GL_COPY_WRITE_BUFFER, s->buffer);
        glBufferStorage(GL_COPY_WRITE_BUFFER, bytes(), NULL, flags | GL_CLIENT_STORAGE_BIT);
        s->mapping = glMapBufferRange(GL_COPY_WRITE_BUFFER, 0, bytes(), flags);
        if (!s->mapping || glGetError()) return false;
    }
    return true;
}

bool transfer_start(unsigned slot, GLuint texture, int x, int y, int w, int h) {
    struct slot *s = &slots[slot];
    if (s->done || !w || !h) return false;
    glBindTexture(GL_TEXTURE_2D, texture);
    glUniform4f(1, x, y, w, h);
    glDispatchCompute((width + 63) / 64, (height + 15) / 16, 1);
    glMemoryBarrier(GL_BUFFER_UPDATE_BARRIER_BIT);
    glBindBuffer(GL_COPY_WRITE_BUFFER, s->buffer);
    glCopyBufferSubData(GL_COPY_READ_BUFFER, GL_COPY_WRITE_BUFFER, 0, 0, bytes());
    // Finish reading the shared SSBO before another dispatch can overwrite it.
    glMemoryBarrier(GL_SHADER_STORAGE_BARRIER_BIT);
    s->done = glFenceSync(GL_SYNC_GPU_COMMANDS_COMPLETE, 0);
    glFlush();
    return s->done && !glGetError();
}

bool transfer_read(unsigned slot, AVFrame *view, bool wait) {
    struct slot *s = &slots[slot];
    GLenum status = glClientWaitSync(s->done, 0, wait ? 1000000000 : 0);
    if (!wait && status == GL_TIMEOUT_EXPIRED) return false;
    if (status != GL_ALREADY_SIGNALED && status != GL_CONDITION_SATISFIED)
        errx(1, "GPU frame transfer failed");
    glDeleteSync(s->done);
    s->done = NULL;
    *view = (AVFrame){.format = AV_PIX_FMT_NV12, .width = width, .height = height,
                      .data = {s->mapping, s->mapping + width * height},
                      .linesize = {width, width}};
    return true;
}

void transfer_close(void) {
    if (!program) return;
    for (unsigned i = 0; i < TRANSFER_SLOTS; i++) {
        if (slots[i].done) glDeleteSync(slots[i].done);
        glDeleteBuffers(1, &slots[i].buffer);
    }
    glDeleteBuffers(1, &packed);
    glDeleteProgram(program);
}
