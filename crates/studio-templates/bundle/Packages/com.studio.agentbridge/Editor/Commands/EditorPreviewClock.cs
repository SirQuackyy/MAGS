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
        static IntPtr process, activity, precision;
        static bool moving;
        static double nextPowerCheck;
        static bool constrained, lowPowerMode;
        static readonly bool defaultPacing =
            Environment.GetEnvironmentVariable("MAGS_DISABLE_MOTION_PACING") == "1";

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

        // Request high timer precision only for actual motion bursts. The
        // lower background cadence never owns a precision token. Power and
        // thermal controls stay in force even during a long held gesture.
        internal static int SceneRate(bool active, double now)
        {
            if (defaultPacing || process==IntPtr.Zero) return active ? 48 : 36;
            if (active && now>=nextPowerCheck)
            {
                constrained=Message(process,sel_registerName("thermalState")).ToInt64()>=2;
                var lowPower=sel_registerName("isLowPowerModeEnabled");
                lowPowerMode=Responds(process,sel_registerName("respondsToSelector:"),lowPower)
                    && Flag(process,lowPower);
                nextPowerCheck=now+1;
            }
            bool precise=active && !constrained;
            if (precise!=moving)
            {
                moving=precise;
                if (precise)
                {
                    // NSActivityLatencyCritical complements the existing
                    // user-initiated activity. No idle-sleep disable bits.
                    var reason=CFStringCreateWithCString(IntPtr.Zero,"MAGS Scene motion",0x08000100);
                    if (reason!=IntPtr.Zero)
                    {
                        try
                        {
                            var token=Begin(process,sel_registerName("beginActivityWithOptions:reason:"),
                                0xFF00000000UL,reason);
                            precision=Message(token,sel_registerName("retain"));
                        }
                        finally { CFRelease(reason); }
                    }
                }
                else EndPrecision();
            }
            return precise && !lowPowerMode ? 60 : active ? 48 : 36;
        }

        [DllImport(ObjC, EntryPoint="objc_msgSend")]
        [return: MarshalAs(UnmanagedType.I1)]
        static extern bool Responds(IntPtr obj, IntPtr selector, IntPtr argument);
        [DllImport(ObjC, EntryPoint="objc_msgSend")]
        [return: MarshalAs(UnmanagedType.I1)]
        static extern bool Flag(IntPtr obj, IntPtr selector);

        static void EndPrecision()
        {
            moving=false;
            if (precision==IntPtr.Zero) return;
            End(process,sel_registerName("endActivity:"),precision);
            Message(precision,sel_registerName("release"));
            precision=IntPtr.Zero;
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
                    // Four or five opportunities per moving frame for render,
                    // readback and publication. Never submit from a worker.
                    double interval = 1.0 / (defaultPacing ? 144 : 240);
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
            EndPrecision();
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
