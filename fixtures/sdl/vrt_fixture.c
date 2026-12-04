/*
 * VRT fixture: a small deterministic SDL app used to test the VRT system
 * end to end as a black box. Builds against SDL2 (default) or SDL3
 * (-DUSE_SDL3). No fonts, no randomness: every frame is a pure function of
 * the options and the input received so far, except the animations, which
 * are there on purpose to exercise screen stabilization.
 *
 * Scene (640x480 by default):
 *   - title bar strip with a checker pattern (fine detail)
 *   - a "button" (40,80 200x60) whose color cycles on every left click
 *   - page dots (400..,420), advanced with N or Right, back with Left
 *   - typed text (SDL text input) drawn as one glyph per code point at (40,200)
 *   - a wheel slider (mouse wheel moves it) at (40,260)
 *   - a "network" tile (400,80 120x60) colored by the first byte of the last
 *     UDP packet received on --udp PORT, and the packet text at (400,150)
 *
 * Glyphs are 5x7 bit patterns derived from the code point, so different
 * strings (Latin, digits, symbols, Hangul...) always look different.
 *
 * Options:
 *   --variant A|B     B moves the button 4 px to the right (a regression); --bug = B
 *   --preset-text S   start with S already "typed" (reference for text input tests)
 *   --anim MS         intro animation length (default 500 ms, 0 = none)
 *   --anim-forever    a tile at (560,300) that changes every frame, forever
 *   --blink           blink a small cursor at (620,50) every 500 ms
 *   --udp N           listen for UDP packets on 127.0.0.1:N
 *   --size WxH        window size;  --pos X,Y  window position
 *   --title S         window title (default "VRT Fixture (SDL2|SDL3)")
 *   --log FILE        append one line per input event received
 *   --crash-after MS  abort() after MS milliseconds
 *   --hang-after MS   stop processing events and drawing after MS ms (not responding)
 *   --grab-focus      raise and focus the window at start (decoy for focus tests)
 *
 * Esc or closing the window quits. SDL_RENDER_DRIVER selects the renderer.
 */
#ifdef USE_SDL3
#include <SDL3/SDL.h>
#include <SDL3/SDL_main.h>
#define FIX_SDL_NAME "SDL3"
#else
#include <SDL.h>
#define FIX_SDL_NAME "SDL2"
#endif

#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#ifdef _WIN32
#include <winsock2.h>
#include <windows.h>
typedef SOCKET sock_t;
#define BAD_SOCK INVALID_SOCKET
#else
#include <arpa/inet.h>
#include <fcntl.h>
#include <netinet/in.h>
#include <sys/socket.h>
#include <unistd.h>
typedef int sock_t;
#define BAD_SOCK (-1)
#endif

#define MAX_TEXT 48

typedef struct {
    int clicks, page, wheel;
    Uint32 text[MAX_TEXT];
    int ntext;
    Uint32 net_text[MAX_TEXT];
    int nnet;
    unsigned char net;
    int bug, blink, anim_forever;
    int anim_ms;
    int w, h;
    Uint64 start_ms;
    unsigned long frame;
} State;

static FILE *g_log = NULL;

static void logev(const char *fmt, const char *a, int x, int y) {
    if (!g_log) return;
    fprintf(g_log, fmt, a, x, y);
    fputc('\n', g_log);
    fflush(g_log);
}

static void fill(SDL_Renderer *r, int x, int y, int w, int h, Uint8 cr, Uint8 cg, Uint8 cb) {
    SDL_SetRenderDrawColor(r, cr, cg, cb, 255);
#ifdef USE_SDL3
    SDL_FRect rc = {(float)x, (float)y, (float)w, (float)h};
#else
    SDL_Rect rc = {x, y, w, h};
#endif
    SDL_RenderFillRect(r, &rc);
}

static Uint64 now_ms(void) { return (Uint64)SDL_GetTicks(); }

/* Decode UTF-8 into code points; returns count appended. */
static int utf8_decode(const char *s, Uint32 *out, int max) {
    const unsigned char *p = (const unsigned char *)s;
    int n = 0;
    while (*p && n < max) {
        Uint32 c;
        int extra;
        if (*p < 0x80) { c = *p; extra = 0; }
        else if ((*p & 0xE0) == 0xC0) { c = *p & 0x1F; extra = 1; }
        else if ((*p & 0xF0) == 0xE0) { c = *p & 0x0F; extra = 2; }
        else { c = *p & 0x07; extra = 3; }
        p++;
        while (extra-- > 0 && (*p & 0xC0) == 0x80) c = (c << 6) | (*p++ & 0x3F);
        out[n++] = c;
    }
    return n;
}

/* 5x7 glyph from a code point: 35 bits of a mixed hash, frame always on top row. */
static void glyph(SDL_Renderer *r, int x, int y, Uint32 cp) {
    Uint32 h = cp * 2654435761u;
    int bx, by;
    h ^= h >> 15;
    h *= 2246822519u;
    h ^= h >> 13;
    fill(r, x, y, 10, 2, 40, 40, 40);
    for (by = 0; by < 6; by++)
        for (bx = 0; bx < 5; bx++)
            if ((h >> (by * 5 + bx)) & 1) fill(r, x + bx * 2, y + 2 + by * 2, 2, 2, 40, 40, 40);
}

static void draw(SDL_Renderer *r, State *s) {
    static const Uint8 colors[3][3] = {{200, 60, 60}, {60, 160, 80}, {60, 90, 200}};
    int i;
    Uint64 t = now_ms() - s->start_ms;

    fill(r, 0, 0, s->w, s->h, 235, 238, 242);
    fill(r, 0, 0, s->w, 40, 40, 60, 120);
    for (i = 0; i < 16; i++) {
        int c = (i % 2) ? 255 : 180;
        fill(r, 300 + i * 8, 10, 8, 8, (Uint8)c, (Uint8)c, (Uint8)c);
    }
    {
        const Uint8 *c = colors[s->clicks % 3];
        fill(r, 40 + (s->bug ? 4 : 0), 80, 200, 60, c[0], c[1], c[2]);
    }
    for (i = 0; i < 4; i++) {
        Uint8 v = (i == s->page % 4) ? 30 : 180;
        fill(r, 400 + i * 30, 420, 16, 16, v, v, v);
    }
    for (i = 0; i < s->ntext; i++) glyph(r, 40 + i * 12, 200, s->text[i]);
    fill(r, 40, 260, 300, 8, 200, 200, 200);
    {
        int pos = s->wheel * 20;
        if (pos < 0) pos = 0;
        if (pos > 280) pos = 280;
        fill(r, 40 + pos, 252, 20, 24, 90, 90, 90);
    }
    fill(r, 400, 80, 120, 60, s->net, (Uint8)(255 - s->net), 128);
    for (i = 0; i < s->nnet; i++) glyph(r, 400 + i * 12, 150, s->net_text[i]);
    if (s->anim_ms > 0 && t < (Uint64)s->anim_ms) fill(r, (int)(t * (Uint64)s->w / (Uint64)s->anim_ms), 44, 40, 6, 255, 200, 0);
    if (s->anim_forever) {
        Uint8 v = (Uint8)(s->frame * 37);
        fill(r, 560, 300, 40, 40, v, (Uint8)(v * 3), 100);
    }
    if (s->blink && (t / 500) % 2 == 0) fill(r, s->w - 20, 50, 8, 16, 0, 0, 0);
    s->frame++;
}

static sock_t open_udp(int port) {
    sock_t sk;
    struct sockaddr_in a;
#ifdef _WIN32
    WSADATA wsa;
    u_long nb = 1;
    WSAStartup(MAKEWORD(2, 2), &wsa);
#endif
    sk = socket(AF_INET, SOCK_DGRAM, 0);
    if (sk == BAD_SOCK) return BAD_SOCK;
    memset(&a, 0, sizeof a);
    a.sin_family = AF_INET;
    a.sin_port = htons((unsigned short)port);
    a.sin_addr.s_addr = htonl(0x7f000001);
    if (bind(sk, (struct sockaddr *)&a, sizeof a) != 0) {
        fprintf(stderr, "udp bind %d failed\n", port);
        return BAD_SOCK;
    }
#ifdef _WIN32
    ioctlsocket(sk, FIONBIO, &nb);
#else
    fcntl(sk, F_SETFL, fcntl(sk, F_GETFL, 0) | O_NONBLOCK);
#endif
    return sk;
}

static void hang_forever(void) {
    for (;;) {
#ifdef _WIN32
        Sleep(1000);
#else
        sleep(1);
#endif
    }
}

int main(int argc, char **argv) {
    State s;
    SDL_Window *win;
    SDL_Renderer *ren;
    sock_t udp = BAD_SOCK;
    int running = 1, i, px = -1, py = -1, grab = 0;
    long crash_after = -1, hang_after = -1;
    const char *title = "VRT Fixture (" FIX_SDL_NAME ")";

    memset(&s, 0, sizeof s);
    s.net = 128;
    s.w = 640;
    s.h = 480;
    s.anim_ms = 500;
    for (i = 1; i < argc; i++) {
        const char *a = argv[i];
        const char *v = (i + 1 < argc) ? argv[i + 1] : NULL;
        if (!strcmp(a, "--bug")) s.bug = 1;
        else if (!strcmp(a, "--variant") && v) { s.bug = (v[0] == 'B' || v[0] == 'b'); i++; }
        else if (!strcmp(a, "--blink")) s.blink = 1;
        else if (!strcmp(a, "--anim-forever")) s.anim_forever = 1;
        else if (!strcmp(a, "--grab-focus")) grab = 1;
        else if (!strcmp(a, "--anim") && v) { s.anim_ms = atoi(v); i++; }
        else if (!strcmp(a, "--udp") && v) { udp = open_udp(atoi(v)); i++; }
        else if (!strcmp(a, "--size") && v) { sscanf(v, "%dx%d", &s.w, &s.h); i++; }
        else if (!strcmp(a, "--pos") && v) { sscanf(v, "%d,%d", &px, &py); i++; }
        else if (!strcmp(a, "--title") && v) { title = v; i++; }
        else if (!strcmp(a, "--preset-text") && v) { s.ntext = utf8_decode(v, s.text, MAX_TEXT); i++; }
        else if (!strcmp(a, "--log") && v) { g_log = fopen(v, "a"); i++; }
        else if (!strcmp(a, "--crash-after") && v) { crash_after = atol(v); i++; }
        else if (!strcmp(a, "--hang-after") && v) { hang_after = atol(v); i++; }
        else if (!strcmp(a, "--version")) {
            printf("vrt_fixture (" FIX_SDL_NAME ")\n");
            return 0;
        }
    }

#ifdef USE_SDL3
    if (!SDL_Init(SDL_INIT_VIDEO)) {
#else
    if (SDL_Init(SDL_INIT_VIDEO) != 0) {
#endif
        fprintf(stderr, "SDL_Init: %s\n", SDL_GetError());
        return 1;
    }
#ifdef USE_SDL3
    win = SDL_CreateWindow(title, s.w, s.h, 0);
    if (win && px >= 0) SDL_SetWindowPosition(win, px, py);
    ren = win ? SDL_CreateRenderer(win, NULL) : NULL;
    if (ren) SDL_SetRenderVSync(ren, 1);
    if (win) SDL_StartTextInput(win);
#else
    win = SDL_CreateWindow(title, px >= 0 ? px : SDL_WINDOWPOS_CENTERED, py >= 0 ? py : SDL_WINDOWPOS_CENTERED, s.w, s.h, 0);
    ren = win ? SDL_CreateRenderer(win, -1, SDL_RENDERER_PRESENTVSYNC) : NULL;
    if (win && !ren) ren = SDL_CreateRenderer(win, -1, SDL_RENDERER_SOFTWARE);
    SDL_StartTextInput();
#endif
    if (!win || !ren) {
        fprintf(stderr, "window/renderer: %s\n", SDL_GetError());
        return 1;
    }
    if (g_log) {
#ifdef USE_SDL3
        const char *rn = SDL_GetRendererName(ren);
#else
        SDL_RendererInfo info;
        const char *rn = SDL_GetRendererInfo(ren, &info) == 0 ? info.name : "?";
#endif
        logev("start renderer=%s %d %d", rn, s.w, s.h);
    }
    if (grab) {
        SDL_RaiseWindow(win);
#ifndef USE_SDL3
        SDL_SetWindowInputFocus(win);
#endif
    }
    s.start_ms = now_ms();

    while (running) {
        SDL_Event e;
        Uint64 t = now_ms() - s.start_ms;
        if (crash_after >= 0 && t >= (Uint64)crash_after) {
            logev("%scrash %d %d", "", 0, 0);
            abort();
        }
        if (hang_after >= 0 && t >= (Uint64)hang_after) {
            logev("%shang %d %d", "", 0, 0);
            hang_forever();
        }
        while (SDL_PollEvent(&e)) {
#ifdef USE_SDL3
            switch (e.type) {
            case SDL_EVENT_QUIT: running = 0; break;
            case SDL_EVENT_KEY_DOWN: {
                int sc = (int)e.key.scancode;
#else
            switch (e.type) {
            case SDL_QUIT: running = 0; break;
            case SDL_KEYDOWN: {
                int sc = (int)e.key.keysym.scancode;
#endif
                logev("key %s%d %d", "", sc, 0);
                if (sc == SDL_SCANCODE_ESCAPE) running = 0;
                if (sc == SDL_SCANCODE_N || sc == SDL_SCANCODE_RIGHT) s.page++;
                if (sc == SDL_SCANCODE_LEFT && s.page > 0) s.page--;
                break;
            }
#ifdef USE_SDL3
            case SDL_EVENT_MOUSE_BUTTON_DOWN: {
                int x = (int)e.button.x, y = (int)e.button.y;
#else
            case SDL_MOUSEBUTTONDOWN: {
                int x = e.button.x, y = e.button.y;
#endif
                logev("click%s %d %d", "", x, y);
                if (e.button.button == SDL_BUTTON_LEFT && x >= 40 + (s.bug ? 4 : 0) && x < 240 + (s.bug ? 4 : 0) && y >= 80 && y < 140)
                    s.clicks++;
                break;
            }
#ifdef USE_SDL3
            case SDL_EVENT_MOUSE_WHEEL: s.wheel += (int)e.wheel.y; logev("wheel%s %d %d", "", (int)e.wheel.y, 0); break;
            case SDL_EVENT_TEXT_INPUT:
#else
            case SDL_MOUSEWHEEL: s.wheel += e.wheel.y; logev("wheel%s %d %d", "", e.wheel.y, 0); break;
            case SDL_TEXTINPUT:
#endif
                logev("text %s %d %d", e.text.text, 0, 0);
                s.ntext += utf8_decode(e.text.text, s.text + s.ntext, MAX_TEXT - s.ntext);
                break;
            }
        }
        if (udp != BAD_SOCK) {
            char buf[512];
            int n = (int)recv(udp, buf, sizeof buf - 1, 0);
            if (n > 0) {
                buf[n] = 0;
                s.net = (unsigned char)buf[0];
                s.nnet = utf8_decode(buf, s.net_text, MAX_TEXT);
                logev("udp %s %d %d", buf, n, 0);
            }
        }
        draw(ren, &s);
        SDL_RenderPresent(ren);
        SDL_Delay(16);
    }
    if (g_log) {
        logev("%squit %d %d", "", 0, 0);
        fclose(g_log);
    }
    SDL_DestroyRenderer(ren);
    SDL_DestroyWindow(win);
    SDL_Quit();
    return 0;
}
