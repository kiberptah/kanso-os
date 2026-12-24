#define GL_GLEXT_PROTOTYPES
#include <SDL.h>
#include <GL/gl.h>
#include <stdio.h>
#include <unistd.h>
int main(int argc, char **argv) {
    if (argc != 2 || SDL_Init(SDL_INIT_VIDEO))
        return 1;
    SDL_GL_SetAttribute(SDL_GL_CONTEXT_MAJOR_VERSION, 3);
    SDL_GL_SetAttribute(SDL_GL_CONTEXT_MINOR_VERSION, 3);
    SDL_GL_SetAttribute(SDL_GL_CONTEXT_PROFILE_MASK, SDL_GL_CONTEXT_PROFILE_CORE);
    SDL_Window *w = SDL_CreateWindow("Bench", 0, 0, 1920, 1080, SDL_WINDOW_OPENGL | SDL_WINDOW_SHOWN);
    if (!w || !SDL_GL_CreateContext(w))
        return 1;
    SDL_GL_SetSwapInterval(0);
    int x, y;
    SDL_GL_GetDrawableSize(w, &x, &y);
    fprintf(stderr, "Renderer %s %dx%d swap %d\n", glGetString(GL_RENDERER), x, y,
            SDL_GL_GetSwapInterval());
    GLuint p = glCreateProgram(), v;
    glGenVertexArrays(1, &v);
    glBindVertexArray(v);
    const char *src[] = {
        "#version 330\nvoid main(){gl_Position=vec4(gl_VertexID==1?3:-1,gl_VertexID==2?3:-1,0,1);}",
        "#version 330\nuniform float t; uniform int steps;out vec4 c;void main(){vec2 "
        "uv=gl_FragCoord.xy/1080.; vec3 q=vec3(uv,t);for(int "
        "i=0;i<steps;i++)q=sin(q.zxy*1.5+q.yzx*.7+vec3(uv,0.1)); c=vec4(q*.5+.5,1);}"};
    for (int i = 0; i < 2; i++) {
        GLuint s = glCreateShader(i ? GL_FRAGMENT_SHADER : GL_VERTEX_SHADER);
        glShaderSource(s, 1, &src[i], 0);
        glCompileShader(s);
        glAttachShader(p, s);
    }
    glLinkProgram(p);
    int linked = 0;
    glGetProgramiv(p, GL_LINK_STATUS, &linked);
    if (!linked)
        return 1;
    glUseProgram(p);
    glUniform1i(glGetUniformLocation(p, "steps"), 1200);
    double start = SDL_GetPerformanceCounter() / (double)SDL_GetPerformanceFrequency();
    for (int i = 0;; i++) {
        SDL_PumpEvents();
        glUniform1f(glGetUniformLocation(p, "t"), i * .002);
        glDrawArrays(GL_TRIANGLES, 0, 3);
        glFinish();
        SDL_GL_SwapWindow(w);
        if (atoi(argv[1])) {
            double d =
                start + i / 90. - SDL_GetPerformanceCounter() / (double)SDL_GetPerformanceFrequency();
            if (d > 0)
                usleep(d * 1000000);
        }
        printf("%.8f\n", SDL_GetPerformanceCounter() / (double)SDL_GetPerformanceFrequency());
        fflush(stdout);
    }
}
