/*
 * puml-render — load a ZOS FFI plugin, invoke one operation, print its JSON.
 *
 * Usage: puml-render PLUGIN OP < input.json
 *
 * This is the small helper used by the gui2proof-pipeline tile: the tile is
 * built with nix glibc, while the zos-plantuml plugin links system libstdc++.
 * Running the plugin through this system-compiled helper keeps the plugin's
 * library search path on /lib/x86_64-linux-gnu inside the pastebin chroot.
 *
 * Build: gcc -O2 -o puml-render puml-render.c -ldl
 */
#include <dlfcn.h>
#include <stdio.h>
#include <stdlib.h>

typedef void *(*init_fn)(const char *);
typedef char *(*invoke_fn)(void *, const char *, const char *);
typedef void (*free_fn)(char *);
typedef void (*destroy_fn)(void *);

int main(int argc, char **argv) {
    if (argc < 3) {
        fprintf(stderr, "usage: puml-render PLUGIN OP < input.json\n");
        return 2;
    }
    void *lib = dlopen(argv[1], RTLD_NOW | RTLD_LOCAL);
    if (!lib) {
        fprintf(stderr, "puml-render: %s\n", dlerror());
        return 1;
    }
    init_fn init = (init_fn)dlsym(lib, "zos_plugin_init");
    invoke_fn invoke = (invoke_fn)dlsym(lib, "zos_plugin_invoke");
    free_fn free_str = (free_fn)dlsym(lib, "zos_plugin_free_string");
    destroy_fn destroy = (destroy_fn)dlsym(lib, "zos_plugin_destroy");
    if (!init || !invoke || !free_str) {
        fprintf(stderr, "puml-render: plugin is missing zos_plugin symbols\n");
        dlclose(lib);
        return 1;
    }

    size_t cap = 65536, len = 0;
    char *buf = malloc(cap);
    if (!buf) {
        dlclose(lib);
        return 1;
    }
    size_t n;
    while ((n = fread(buf + len, 1, cap - len - 1, stdin)) > 0) {
        len += n;
        if (len + 1 >= cap) {
            cap *= 2;
            char *next = realloc(buf, cap);
            if (!next) {
                free(buf);
                dlclose(lib);
                return 1;
            }
            buf = next;
        }
    }
    buf[len] = '\0';

    void *handle = init("{}");
    if (!handle) {
        fprintf(stderr, "puml-render: zos_plugin_init returned null\n");
        free(buf);
        dlclose(lib);
        return 1;
    }
    char *answer = invoke(handle, argv[2], buf);
    if (!answer) {
        fprintf(stderr, "puml-render: zos_plugin_invoke returned null\n");
        if (destroy) destroy(handle);
        free(buf);
        dlclose(lib);
        return 1;
    }
    fputs(answer, stdout);
    fputc('\n', stdout);
    free_str(answer);
    if (destroy) destroy(handle);
    dlclose(lib);
    free(buf);
    return 0;
}
