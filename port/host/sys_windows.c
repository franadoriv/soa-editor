/* What differs between systems, for Windows: the fixed memory mapping, fault reports and the search
 * of a disc file. Host code. The Linux counterpart is sys_posix.c.
 *
 * The program is 32-bit and linked "large address aware" (tools/port/build.py): on 64-bit Windows
 * that gives it the whole 4 GB, so the console's addresses from 0x80000000 up are its to map. */
#ifdef _WIN32
#include <stdio.h>
#include <string.h>

#define WIN32_LEAN_AND_MEAN
#include <windows.h>

#include "port_host.h"

double port_sys_seconds(void)
{
    LARGE_INTEGER now, frequency;

    QueryPerformanceCounter(&now);
    QueryPerformanceFrequency(&frequency);
    return (double)now.QuadPart / (double)frequency.QuadPart;
}

void port_sys_backtrace(void)
{
    void *frames[48];
    unsigned count = CaptureStackBackTrace(0, 48, frames, NULL), i;

    /* Addresses only; build/port-win/soal.map (written by the linker) names them. */
    for (i = 0; i < count; i++) fprintf(stderr, "  at %p\n", frames[i]);
}

static LONG WINAPI on_fault(EXCEPTION_POINTERS *info)
{
    const EXCEPTION_RECORD *record = info->ExceptionRecord;
    void *address = record->NumberParameters >= 2 ? (void *)record->ExceptionInformation[1] : NULL;

    fprintf(stderr, "[port] FATAL: exception %08lX at address %p, pc %p, frame %u\n", record->ExceptionCode,
            address, record->ExceptionAddress, port_frame);
    {
        /* The callers of the code that faulted, by its frame pointers (the build keeps them); the
         * handler's own stack says nothing. tools/port/callers.py names the addresses. */
        const uintptr_t *frame = (const uintptr_t *)info->ContextRecord->Ebp;
        MEMORY_BASIC_INFORMATION memory;
        int depth;

        fprintf(stderr, "  at %p\n", record->ExceptionAddress);
        for (depth = 0; depth < 48 && frame; depth++) {
            if (!VirtualQuery(frame, &memory, sizeof memory) || memory.State != MEM_COMMIT ||
                (memory.Protect & (PAGE_NOACCESS | PAGE_GUARD)) || ((uintptr_t)frame & 3)) break;
            if (!frame[1]) break;
            fprintf(stderr, "  at %p\n", (void *)frame[1]);
            if (frame[0] <= (uintptr_t)frame) break; /* the chain goes up the stack or ends */
            frame = (const uintptr_t *)frame[0];
        }
    }
    fflush(stderr);
    ExitProcess(3);
    return EXCEPTION_EXECUTE_HANDLER;
}

void port_sys_catch_faults(void)
{
    SetUnhandledExceptionFilter(on_fault);
    SetErrorMode(SEM_FAILCRITICALERRORS | SEM_NOGPFAULTERRORBOX); /* no dialog: this may run unattended */
}

void port_sys_map_memory(void)
{
    /* One block of memory seen at two addresses, as the console's RAM is through its cached and
     * uncached mirrors. */
    HANDLE ram = CreateFileMappingA(INVALID_HANDLE_VALUE, NULL, PAGE_READWRITE, 0, GUEST_RAM_SIZE, NULL);

    if (!ram) port_fatal("cannot create the RAM image");
    if (MapViewOfFileEx(ram, FILE_MAP_ALL_ACCESS, 0, 0, GUEST_RAM_SIZE, (void *)GUEST_RAM_BASE) != (void *)GUEST_RAM_BASE)
        port_fatal("cannot map RAM at %08X (error %lu)", GUEST_RAM_BASE, GetLastError());
    if (MapViewOfFileEx(ram, FILE_MAP_ALL_ACCESS, 0, 0, GUEST_RAM_SIZE, (void *)GUEST_UNCACHED_BASE) !=
        (void *)GUEST_UNCACHED_BASE)
        port_fatal("cannot map the uncached RAM mirror at %08X (error %lu)", GUEST_UNCACHED_BASE, GetLastError());
    if (VirtualAlloc((void *)GUEST_HW_BASE, GUEST_HW_SIZE, MEM_RESERVE | MEM_COMMIT, PAGE_READWRITE) !=
        (void *)GUEST_HW_BASE)
        port_fatal("cannot map the hardware register area at %08X (error %lu)", GUEST_HW_BASE, GetLastError());
}

void port_sys_make_folder_for(const char *path)
{
    char folder[MAX_PATH];
    size_t i;

    for (i = 0; path[i] && i + 1 < sizeof folder; i++) {
        if ((path[i] == '/' || path[i] == '\\') && i > 0 && path[i - 1] != ':') {
            memcpy(folder, path, i);
            folder[i] = '\0';
            CreateDirectoryA(folder, NULL); /* fails when it exists, which is fine */
        }
    }
}

/* Names on the disc compare without case, and so does the file system here. */
int port_sys_find_file(const char *root, const char *path, char *host, size_t size, uint32_t *bytes, int *directory)
{
    WIN32_FILE_ATTRIBUTE_DATA info;

    snprintf(host, size, "%s/%s", root, path);
    if (!GetFileAttributesExA(host, GetFileExInfoStandard, &info)) return 0;
    *bytes = info.nFileSizeLow;
    *directory = (info.dwFileAttributes & FILE_ATTRIBUTE_DIRECTORY) != 0;
    return 1;
}
#endif
