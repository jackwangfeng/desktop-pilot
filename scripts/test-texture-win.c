// x86_64-w64-mingw32-gcc -O2 -Wall -std=c11 scripts/test-texture-win.c -o test.exe
// Pure CPU staging check. Does not start Flutter, capture a screen or need D3D.
#include <windows.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#define PILOT_TEXTURE_PACK_TEST
#include "../windows-agent/texture.h"

static void reference(uint32_t *dst, const uint8_t *src, int stride, int w, int h) {
    for (int y = 0; y < h; ++y)
        texture_row(dst + y * stride, src + y * stride * 4, w);
}

static void check(int stride, int l, int w, int h) {
    int count = w * h;
    unsigned char *raw = malloc(1 + (stride * (h - 1) + l + w) * 4);
    unsigned char *src = raw + 1 + l * 4;
    uint32_t *out = malloc((count + 2) * 4);
    for (int i = 0; i < ((h - 1) * stride + w) * 4; ++i)
        src[i] = (unsigned char)(i * 31 + (i >> 10));
    out[0] = out[count + 1] = 0x12345678;
    texture_pack(out + 1, src, stride, w, h);
    for (int y = 0; y < h; ++y) {
        for (int x = 0; x < w; ++x) {
            unsigned char *s = src + (y * stride + x) * 4;
            unsigned char *p = (unsigned char *)(out + 1 + y * w + x);
            if (s[0] != p[2] || s[1] != p[1] || s[2] != p[0] || s[3] != p[3]) abort();
        }
        texture_row(out + 1, src + y * stride * 4, w);
        for (int x = 0; x < w; ++x) {
            unsigned char *s = src + (y * stride + x) * 4;
            unsigned char *p = (unsigned char *)(out + 1 + x);
            if (s[0] != p[2] || s[1] != p[1] || s[2] != p[0] || s[3] != p[3]) abort();
        }
    }
    if (out[0] != 0x12345678 || out[count + 1] != 0x12345678) abort();
    free(raw);
    free(out);
}

static void bench(int w, int h) {
    const int stride = 2560;
    uint32_t *out = malloc(stride*h*4);
    unsigned char *src = malloc(stride*h*4);
    memset(src, 99, stride*h*4);
    LARGE_INTEGER f, a, b;
    QueryPerformanceFrequency(&f);
    double samples[2][31];
    int runs = 1 + 1000000 / (w*h);
    for (int i = -1; i < 31; ++i) {
        for (int j = 0; j < 2; ++j) {
            int fast = (i+j)&1;
            QueryPerformanceCounter(&a);
            for (int k = 0; k < runs; ++k) {
                if (fast) texture_pack(out, src, stride, w, h);
                else reference(out, src, stride, w, h);
                __asm__ volatile ("" ::: "memory");
            }
            QueryPerformanceCounter(&b);
            if (i < 0) continue;
            double value = (b.QuadPart-a.QuadPart) * 1000000. / f.QuadPart / runs;
            int n = i;
            while (n > 0 && samples[fast][n-1] > value) {
                samples[fast][n] = samples[fast][n-1];
                --n;
            }
            samples[fast][n] = value;
        }
    }
    printf("%dx%d baseline_us %.3f packed_us %.3f\n",w,h,samples[0][15],samples[1][15]);
    free(src);
    free(out);
}

int main(void) {
    for (int i = 1; i < 133; ++i) {
        check(i,0,i,13);
        check(i+23,23,i,17);
    }
    check(3840,3,3837,2160);
    check(3840,0,3840,2160);
    printf("PASS 266 layouts, avx2=%d\n", !!__builtin_cpu_supports("avx2"));
    bench(32,900);
    bench(128,128);
    bench(800,540);
    bench(2560,1440);
    return 0;
}
