#if UNITY_6000_0_OR_NEWER && STUDIO_HAS_URP && UNITY_EDITOR_OSX
using System;
using System.Runtime.InteropServices;
using System.Threading;

// Only an attached Edit Mode viewport owns a timer. The normal editor update
// remains installed for control, teardown, idle heartbeats and fallback.
namespace Studio.AgentBridge
{
    internal static class EditorPreviewClock
    {
        const string CF = "/System/Library/Frameworks/CoreFoundation.framework/CoreFoundation";
        [UnmanagedFunctionPointer(CallingConvention.Cdecl)]
        delegate void Callback(IntPtr timer, IntPtr context);
        [DllImport(CF)] static extern IntPtr CFRunLoopGetMain();
        [DllImport(CF)] static extern IntPtr CFRunLoopGetCurrent();
        [DllImport(CF)] static extern double CFAbsoluteTimeGetCurrent();
        [DllImport(CF)] static extern IntPtr CFRunLoopTimerCreate(IntPtr allocator, double fire,
            double interval, ulong flags, long order, Callback callback, IntPtr context);
        [DllImport(CF)] static extern void CFRunLoopTimerInvalidate(IntPtr timer);
        [DllImport(CF)] static extern void CFRunLoopAddTimer(IntPtr loop, IntPtr timer, IntPtr mode);
        [DllImport(CF)] static extern void CFRelease(IntPtr value);
        [DllImport(CF)] static extern IntPtr CFStringCreateWithCString(IntPtr allocator, string value, uint encoding);

        // App Nap can otherwise coalesce a fully occluded Editor's timers
        // after tens of seconds, even while the desktop consumes the video.
        const string ObjC = "/usr/lib/libobjc.A.dylib";
        [DllImport(ObjC)] static extern IntPtr objc_getClass(string name);
        [DllImport(ObjC)] static extern IntPtr sel_registerName(string name);
        [DllImport(ObjC, EntryPoint="objc_msgSend")] static extern IntPtr Message(IntPtr obj, IntPtr selector);
        [DllImport(ObjC, EntryPoint="objc_msgSend")] static extern IntPtr Begin(IntPtr obj, IntPtr selector, ulong options, IntPtr reason);
        [DllImport(ObjC, EntryPoint="objc_msgSend")] static extern void End(IntPtr obj, IntPtr selector, IntPtr token);
        static IntPtr process, activity;

        static void BeginVideo()
        {
            // NSActivityUserInitiatedAllowingIdleSystemSleep. This lease
            // changes no preferences and never prevents idle or display sleep.
            const ulong options = 0x00EFFFFF;
            var reason=CFStringCreateWithCString(IntPtr.Zero,"MAGS live Scene preview",0x08000100);
            if (reason==IntPtr.Zero) return;
            try
            {
                process=Message(objc_getClass("NSProcessInfo"),sel_registerName("processInfo"));
                var token=Begin(process,sel_registerName("beginActivityWithOptions:reason:"),options,reason);
                activity=Message(token,sel_registerName("retain"));
            }
            finally { CFRelease(reason); }
        }

        static readonly Callback callback = OnTimer;
        static IntPtr timer;
        static Action tick;
        static int thread;
        public static bool Running => timer != IntPtr.Zero;

        public static void Start(Action pump)
        {
            if (Running || Environment.GetEnvironmentVariable("MAGS_DISABLE_PREVIEW_CLOCK") == "1") return;
            try
            {
                if (CFRunLoopGetCurrent() != CFRunLoopGetMain()) return;
                thread = Thread.CurrentThread.ManagedThreadId;
                // Default mode excludes tracking and modal loops. Retain the
                // delegate until the last native callback has been invalidated.
                IntPtr mode = CFStringCreateWithCString(IntPtr.Zero, "kCFRunLoopDefaultMode", 0x08000100);
                if (mode == IntPtr.Zero) return;
                try
                {
                    const double interval = 1.0 / 108;
                    timer = CFRunLoopTimerCreate(IntPtr.Zero, CFAbsoluteTimeGetCurrent() + interval,
                        interval, 0, 0, callback, IntPtr.Zero);
                    if (!Running) return;
                    BeginVideo();
                    tick = pump;
                    CFRunLoopAddTimer(CFRunLoopGetMain(), timer, mode);
                }
                finally { CFRelease(mode); }
            }
            catch (Exception) { Stop(); }
        }

        static void OnTimer(IntPtr source, IntPtr context)
        {
            if (source != timer || Thread.CurrentThread.ManagedThreadId != thread) return;
            try { tick?.Invoke(); }
            catch (Exception) { Stop(); } // Never unwind a managed exception through CoreFoundation.
        }

        public static void Stop()
        {
            tick = null;
            if (activity!=IntPtr.Zero)
            {
                End(process,sel_registerName("endActivity:"),activity);
                Message(activity,sel_registerName("release"));
                activity=IntPtr.Zero;
            }
            var old = timer;
            timer = IntPtr.Zero;
            if (old == IntPtr.Zero) return;
            CFRunLoopTimerInvalidate(old);
            CFRelease(old);
        }
    }
}
#endif
