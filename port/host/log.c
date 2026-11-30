/* Environment settings and diagnostics shared by the game and native renderer. */
#include <stdarg.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#include "port_host.h"

const char *port_setting(const char *name, const char *fallback)
{
    const char *value = getenv(name);
    return value && *value ? value : fallback;
}

long port_setting_number(const char *name, long fallback)
{
    const char *value = getenv(name);
    return value && *value ? strtol(value, NULL, 0) : fallback;
}

/* SOAL_TRACE is a list of topics ("dvd,gx"); a host file asks whether its topic is on. */
int port_trace(const char *topic)
{
    static const char *list;
    static int read;
    const char *found;
    size_t length;

    if (!read) { /* asked for every vertex: look the setting up once */
        list = getenv("SOAL_TRACE");
        read = 1;
    }
    if (!list) return 0;
    length = strlen(topic);
    for (found = strstr(list, topic); found; found = strstr(found + 1, topic)) {
        if ((found == list || found[-1] == ',') && (found[length] == '\0' || found[length] == ',')) return 1;
    }
    return 0;
}

void port_log(const char *format, ...)
{
    va_list arguments;
    va_start(arguments, format);
    fputs("[port] ", stderr);
    vfprintf(stderr, format, arguments);
    fputc('\n', stderr);
    va_end(arguments);
}

void port_fatal(const char *format, ...)
{
    va_list arguments;
    va_start(arguments, format);
    fputs("[port] FATAL: ", stderr);
    vfprintf(stderr, format, arguments);
    fputc('\n', stderr);
    va_end(arguments);
    port_sys_backtrace();
    exit(2);
}
