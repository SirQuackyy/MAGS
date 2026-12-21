// Main-thread handoff only. The caller first verifies the attached Editor's
// protocol, project and PID. Never launch or look up another Editor by name.
#define __STDC_WANT_LIB_EXT1__ 1
#import <AppKit/AppKit.h>
#include <errno.h>
#include <limits.h>
#include <stdlib.h>
#include <string.h>
#include <strings.h>
#include <sys/stat.h>
#include <sys/sysctl.h>

static NSRunningApplication *requestedEditor;

static NSRunningApplication *unity_application(int pid) {
    if (pid <= 0) return nil;
    NSRunningApplication *app = [NSRunningApplication runningApplicationWithProcessIdentifier:pid];
    if (!app || app.terminated || app.processIdentifier != pid ||
        ![app.bundleIdentifier isEqualToString:@"com.unity3d.UnityEditor5.x"] ||
        !app.executableURL.isFileURL ||
        ![app.executableURL.lastPathComponent isEqualToString:@"Unity"]) return nil;
    return app;
}

// Darwin KERN_PROCARGS2 contains argc, the executable path, NUL padding,
// argc NUL-terminated arguments, and possibly environment data. Stop at argc.
static int matches_project(const char *bytes, size_t size, const char *executable,
                           const char *canonical_project_path) {
    int argc;
    if (size <= sizeof(argc)) return 0;
    memcpy(&argc, bytes, sizeof(argc));
    if (argc < 3 || argc > 4096) return 0;
    const char *end = bytes + size;
    const char *path = bytes + sizeof(argc);
    const char *stop = memchr(path, 0, end - path);
    char image[PATH_MAX], expected[PATH_MAX];
    if (!stop || *path != '/' || !executable || !realpath(path, image) ||
        !realpath(executable, expected) || strcmp(image, expected) != 0) return 0;

    const char *arg = stop + 1;
    while (arg < end && *arg == 0) ++arg;
    const char *project = NULL;
    int want_path = 0;
    for (int i = 0; i < argc; ++i) {
        if (arg >= end || !(stop = memchr(arg, 0, end - arg))) return 0;
        if (i == 0) {
            const char *name = strrchr(arg, '/');
            if (strcmp(name ? name + 1 : arg, "Unity") != 0) return 0;
        } else if (want_path) {
            if (*arg != '/' || stop - arg >= PATH_MAX) return 0;
            project = arg;
            want_path = 0;
        } else if (strcasecmp(arg, "-projectPath") == 0) {
            if (project) return 0;
            want_path = 1;
        } else if (strcasecmp(arg, "-batchmode") == 0 || strcasecmp(arg, "--batchmode") == 0 ||
                   strncasecmp(arg, "-batchmode=", 11) == 0 ||
                   strncasecmp(arg, "--batchmode=", 12) == 0 ||
                   strncasecmp(arg, "-projectPath=", 13) == 0 ||
                   strncasecmp(arg, "--projectPath", 13) == 0) {
            return 0;
        }
        arg = stop + 1;
    }
    char resolved[PATH_MAX];
    struct stat info;
    return project && !want_path && realpath(project, resolved) &&
           strcmp(resolved, canonical_project_path) == 0 &&
           stat(resolved, &info) == 0 && S_ISDIR(info.st_mode);
}

static int verify_project(int pid, const char *executable, const char *canonical_project_path) {
    if (!canonical_project_path || *canonical_project_path != '/' ||
        strnlen(canonical_project_path, PATH_MAX) >= PATH_MAX) return -1;

    int mib[] = {CTL_KERN, KERN_PROCARGS2, pid};
    size_t size = ARG_MAX;
    char *buffer = malloc(size);
    if (!buffer) return -1;
    int result = -1;
    if (sysctl(mib, 3, buffer, &size, NULL, 0) == 0) {
        if (size <= ARG_MAX && matches_project(buffer, size, executable, canonical_project_path))
            result = 1;
    } else if (errno == EACCES || errno == EPERM) {
        result = 0;
    }
    // No command lines, unrelated arguments or environment leave this scope.
    memset_s(buffer, ARG_MAX, 0, ARG_MAX);
    free(buffer);
    return result;
}

int mags_focus_unity(int pid, const char *canonical_project_path) {
    @autoreleasepool {
        @try {
            if (!NSThread.isMainThread) return -1;
            requestedEditor = nil;
            NSRunningApplication *app = unity_application(pid);
            if (!app) return -1;
            int identity = verify_project(pid, app.executableURL.fileSystemRepresentation,
                                          canonical_project_path);
            if (identity != 1) return identity;
            if (![app isEqual:unity_application(pid)]) return -1;

            BOOL allowed = app.active;
            if (!allowed) {
                if (@available(macOS 14.0, *)) {
                    [NSApp yieldActivationToApplication:app];
                    allowed = [app activateFromApplication:NSRunningApplication.currentApplication
                                                   options:0];
                } else {
                    allowed = [app activateWithOptions:0];
                }
            }
            if (!allowed) return 0;
            requestedEditor = app;
            return 1;
        } @catch (NSException *exception) {
            return -1;
        }
    }
}

// Poll on a later main-loop turn. A successful activation request alone does
// not prove the OS actually brought this instance to the foreground.
int mags_unity_is_active(int pid) {
    @autoreleasepool {
        @try {
            if (!NSThread.isMainThread || !requestedEditor) return 0;
            NSRunningApplication *app = unity_application(pid);
            return app && [requestedEditor isEqual:app] && app.active;
        } @catch (NSException *exception) {
            return 0;
        }
    }
}

// Read-only process-local focus latch for the opt-in detached preview replay.
// GPUI mainWindow can stay set while another application owns the keyboard.
// A macOS activation loss, including one between samples, ends this run.
// One replay per disposable process, and no observer in normal use.
int mags_preview_replay_foreground(void) {
    if (!NSThread.isMainThread || !NSApp) return -1;
    static id observer;
    static BOOL lost = NO;
    static BOOL seen = NO;
    if (!observer) {
        observer = [NSNotificationCenter.defaultCenter
            addObserverForName:NSApplicationWillResignActiveNotification
                       object:NSApp
                        queue:nil
                   usingBlock:^(NSNotification *note) {
                       (void)note;
                       lost = YES;
                   }];
    }
    if (!observer || lost) return -1;
    if (!NSApp.isActive) {
        if (seen) lost = YES;
        return lost ? -1 : 0;
    }
    seen = YES;
    return NSApp.keyWindow ? 1 : 2;
}
