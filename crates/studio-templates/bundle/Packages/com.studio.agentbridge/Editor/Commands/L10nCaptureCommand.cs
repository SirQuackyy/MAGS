using System;
using System.Collections.Generic;
using System.IO;
using System.Reflection;
using Newtonsoft.Json.Linq;
using UnityEditor;
using UnityEditor.SceneManagement;
using UnityEngine;
using UnityEngine.SceneManagement;
using UnityEngine.UIElements;
#if STUDIO_HAS_LOCALIZATION
using UnityEngine.Localization.Settings;
#endif

namespace Studio.AgentBridge
{
    /// <summary>
    /// <c>l10n_capture</c> (0.10.0): localization visual QA. For every screen × locale ×
    /// resolution, renders the screen in Play Mode with the translated strings substituted and
    /// measures every text element: its box, the size the text wants, ellipsis, characters the
    /// element's font cannot draw. UI Toolkit screens (<c>.uxml</c>) render into a RenderTexture
    /// through a temporary UIDocument + PanelSettings (copied from the project's first
    /// PanelSettings asset); uGUI / TextMeshPro scenes (<c>.unity</c>) are loaded in Play Mode,
    /// their Text / TMP_Text strings replaced and measured (TextMeshPro is read by reflection, no
    /// package dependency), and the Game view captured. Substitution is by source text →
    /// translation (<c>locales[].texts</c>); with com.unity.localization the selected locale is
    /// also switched so bound strings follow. Nothing is saved: the temporary objects are
    /// destroyed and Play Mode is exited at the end.
    /// </summary>
    internal static class L10nCaptureCommand
    {
        public const int MaxScreens = 60;
        public const int MaxLocales = 40;
        public const int MaxResolutions = 6;
        public const int MaxElements = 20000;

        [CliCommand("l10n_capture", Exclusive = true,
            Description = "Localization visual QA: render UI screens (UXML) and uGUI/TMP scenes per locale × resolution with translated strings and measure text overflow, ellipsis and missing glyphs (Play Mode).")]
        public static object Run(JObject args)
        {
            if (EditorApplication.isPlayingOrWillChangePlaymode) throw new CliException("exit Play Mode before a localization capture");
            JArray screens = args["screens"] as JArray;
            if (screens == null || screens.Count == 0) throw new CliException("screens: at least one screen is required");
            if (screens.Count > MaxScreens) throw new CliException("at most " + MaxScreens + " screens per capture");
            var cleanScreens = new JArray();
            foreach (JToken t in screens)
            {
                string path = ProjectPaths.NormalizeAssetPath((string)t["path"] ?? "");
                string kind = (string)t["kind"] ?? (path.EndsWith(".unity", StringComparison.OrdinalIgnoreCase) ? "scene" : "uxml");
                if (kind == "uxml")
                {
                    if (AssetDatabase.LoadAssetAtPath<VisualTreeAsset>(path) == null) throw new CliException("UXML not found: " + path);
                }
                else if (kind == "scene")
                {
                    if (AssetDatabase.LoadAssetAtPath<SceneAsset>(path) == null) throw new CliException("scene not found: " + path);
                }
                else throw new CliException("screen kind must be uxml or scene: " + kind);
                cleanScreens.Add(new JObject { ["path"] = path, ["kind"] = kind });
            }
            JArray locales = args["locales"] as JArray;
            if (locales == null || locales.Count == 0) throw new CliException("locales: at least one locale is required");
            if (locales.Count > MaxLocales) throw new CliException("at most " + MaxLocales + " locales per capture");
            foreach (JToken l in locales)
            {
                string code = (string)l["code"];
                if (string.IsNullOrEmpty(code) || code.Length > 16) throw new CliException("every locale needs a code");
                foreach (char c in code)
                {
                    if (!(char.IsLetterOrDigit(c) || c == '-' || c == '_')) throw new CliException("bad locale code: " + code);
                }
            }
            JArray res = args["resolutions"] as JArray ?? new JArray { new JArray(1920, 1080) };
            if (res.Count == 0 || res.Count > MaxResolutions) throw new CliException("1–" + MaxResolutions + " resolutions");
            foreach (JToken r in res)
            {
                int w = JUtil.Int(r[0], 0), h = JUtil.Int(r[1], 0);
                if (w < 64 || h < 64 || w > 8192 || h > 8192) throw new CliException("resolutions are [width, height] between 64 and 8192");
            }
            string id = Bridge.CurrentRequestId;
            if (!BridgeRequest.IsSafeId(id)) id = Guid.NewGuid().ToString("N");
            string outRel = CliArgs.Str(args, "out", "Library/AgentBridge/l10n-qa/" + id);
            string outDir = ProjectPaths.FullUnderProject(outRel);
            PlayModeHelper.EnsureScenesSaved(args);

            // task list: every UXML screen × locale × resolution, every scene × locale (Game view size)
            var tasks = new JArray();
            foreach (JObject s in cleanScreens)
            {
                foreach (JObject l in locales)
                {
                    if ((string)s["kind"] == "uxml")
                    {
                        foreach (JToken r in res) tasks.Add(new JObject { ["screen"] = s["path"], ["kind"] = "uxml", ["locale"] = l["code"], ["w"] = r[0], ["h"] = r[1] });
                    }
                    else tasks.Add(new JObject { ["screen"] = s["path"], ["kind"] = "scene", ["locale"] = l["code"] });
                }
            }
            var texts = new JObject();
            var rtl = new JObject();
            foreach (JObject l in locales)
            {
                texts[(string)l["code"]] = l["texts"] as JObject ?? new JObject();
                rtl[(string)l["code"]] = JUtil.Bool(l["rtl"], false);
            }
            return CliAsync.Start<L10nCaptureJob>(new JObject
            {
                ["phase"] = "init",
                ["tasks"] = tasks,
                ["texts"] = texts,
                ["rtl"] = rtl,
                ["next"] = 0,
                ["outDir"] = outDir,
                ["outRel"] = outRel.Replace('\\', '/').TrimEnd('/'),
                ["shots"] = new JArray(),
                ["elements"] = new JArray(),
                ["warnings"] = new JArray(),
            });
        }

        // ------------------------------------------------------------ helpers

        internal static Type FindType(string fullName)
        {
            foreach (Assembly a in AppDomain.CurrentDomain.GetAssemblies())
            {
                Type t = a.GetType(fullName, false);
                if (t != null) return t;
            }
            return null;
        }

        /// <summary>Characters (as strings) a font asset / Font cannot draw; whitespace and controls skipped.</summary>
        internal static JArray MissingGlyphs(object font, string text)
        {
            var missing = new JArray();
            if (font == null || string.IsNullOrEmpty(text)) return missing;
            MethodInfo hasChar = null;
            object[] argTemplate = null;
            Type ft = font.GetType();
            // UI Toolkit FontAsset / TMP_FontAsset: HasCharacter(char/uint, bool searchFallbacks, bool tryAddCharacter)
            foreach (MethodInfo m in ft.GetMethods(BindingFlags.Public | BindingFlags.Instance))
            {
                if (m.Name != "HasCharacter") continue;
                ParameterInfo[] p = m.GetParameters();
                if (p.Length == 3 && p[0].ParameterType == typeof(char)) { hasChar = m; argTemplate = new object[3]; break; }
                if (p.Length == 1 && p[0].ParameterType == typeof(char) && hasChar == null) { hasChar = m; argTemplate = new object[1]; }
            }
            if (hasChar == null) return missing;
            var seen = new HashSet<char>();
            foreach (char c in text)
            {
                if (char.IsWhiteSpace(c) || char.IsControl(c) || char.IsSurrogate(c) || c == '\u00AD' || (c >= '\u200B' && c <= '\u200F')) continue;
                if (!seen.Add(c)) continue;
                object[] a = (object[])argTemplate.Clone();
                a[0] = c;
                if (a.Length == 3) { a[1] = true; a[2] = true; } // search fallbacks; dynamic assets may add the glyph
                bool ok;
                try { ok = (bool)hasChar.Invoke(font, a); }
                catch (Exception) { continue; }
                if (!ok)
                {
                    missing.Add(c.ToString());
                    if (missing.Count >= 64) break;
                }
            }
            return missing;
        }

        internal static object Prop(object o, string name)
        {
            if (o == null) return null;
            PropertyInfo p = o.GetType().GetProperty(name, BindingFlags.Public | BindingFlags.Instance);
            return p != null && p.CanRead ? p.GetValue(o) : null;
        }

        internal static bool SetProp(object o, string name, object value)
        {
            if (o == null) return false;
            PropertyInfo p = o.GetType().GetProperty(name, BindingFlags.Public | BindingFlags.Instance);
            if (p == null || !p.CanWrite) return false;
            p.SetValue(o, value);
            return true;
        }

        internal static JArray Rect4(Rect r) => new JArray(Math.Round(r.x, 1), Math.Round(r.y, 1), Math.Round(r.width, 1), Math.Round(r.height, 1));

        internal static UnityEngine.Object[] FindAll(Type t)
        {
            if (t == null) return new UnityEngine.Object[0];
#if UNITY_6000_5_OR_NEWER
            UnityEngine.Object[] found = UnityEngine.Object.FindObjectsByType(t, FindObjectsInactive.Exclude);
#else
            UnityEngine.Object[] found = UnityEngine.Object.FindObjectsByType(t, FindObjectsInactive.Exclude, FindObjectsSortMode.None);
#endif
            return found;
        }

        internal static void SelectLocale(string code, JArray warnings)
        {
#if STUDIO_HAS_LOCALIZATION
            try
            {
                if (LocalizationSettings.HasSettings && LocalizationSettings.AvailableLocales != null)
                {
                    foreach (var loc in LocalizationSettings.AvailableLocales.Locales)
                    {
                        if (loc != null && loc.Identifier.Code == code)
                        {
                            LocalizationSettings.SelectedLocale = loc;
                            return;
                        }
                    }
                }
            }
            catch (Exception e)
            {
                if (warnings.Count < 50) warnings.Add("selecting locale " + code + ": " + e.Message);
            }
#endif
        }
    }

    /// <summary>Play-mode job behind <c>l10n_capture</c>: one task (screen × locale × size) per few frames.</summary>
    internal sealed class L10nCaptureJob : ICliJob
    {
        // Live objects of the current task (Play Mode only; rebuilt if a reload drops them).
        static GameObject s_go;
        static PanelSettings s_panel;
        static RenderTexture s_rt;
        static int s_task = -1;
        static int s_readyFrame;
        static string s_stage;

        public void Tick(CliJobContext job)
        {
            switch (job.Phase)
            {
                case "init":
                    PlayModeHelper.SetStartScene(job, null);
                    PlayModeHelper.Enter(job);
                    return;
                case "entering":
                    if (PlayModeHelper.CheckEnterFailed(job)) return;
                    if (!PlayModeHelper.IsSettled(job)) return;
                    job.Phase = "tasks";
                    s_task = -1;
                    return;
                case "tasks":
                    if (!EditorApplication.isPlaying)
                    {
                        Cleanup();
                        PlayModeHelper.RestoreStartScene(job);
                        job.Fail("play mode ended during the localization capture");
                        return;
                    }
                    StepTasks(job);
                    return;
                case "exiting":
                    if (!PlayModeHelper.IsStopped) return;
                    PlayModeHelper.RestoreStartScene(job);
                    job.Complete(new JObject
                    {
                        ["shots"] = job.State["shots"],
                        ["elements"] = job.State["elements"],
                        ["warnings"] = job.State["warnings"],
                    });
                    return;
                default:
                    job.Fail("unexpected phase " + job.Phase);
                    return;
            }
        }

        static void StepTasks(CliJobContext job)
        {
            var tasks = (JArray)job.State["tasks"];
            int next = JUtil.Int(job.State["next"], 0);
            var warnings = (JArray)job.State["warnings"];
            if (next >= tasks.Count)
            {
                Cleanup();
                PlayModeHelper.Exit(job);
                return;
            }
            var task = (JObject)tasks[next];
            string kind = (string)task["kind"];
            try
            {
                if (s_task != next)
                {
                    Cleanup();
                    s_task = next;
                    s_stage = "setup";
                }
                if (kind == "uxml") StepUxml(job, task);
                else StepScene(job, task);
            }
            catch (Exception e)
            {
                if (warnings.Count < 200) warnings.Add((string)task["screen"] + " (" + (string)task["locale"] + "): " + e.Message);
                Cleanup();
                job.State["next"] = next + 1;
            }
        }

        static JObject TextsFor(CliJobContext job, string locale) => job.State["texts"][locale] as JObject ?? new JObject();

        // ---------------------------------------------------------- UI Toolkit

        static void StepUxml(CliJobContext job, JObject task)
        {
            string screen = (string)task["screen"];
            string locale = (string)task["locale"];
            int w = JUtil.Int(task["w"], 1920), h = JUtil.Int(task["h"], 1080);
            var warnings = (JArray)job.State["warnings"];
            switch (s_stage)
            {
                case "setup":
                {
                    L10nCaptureCommand.SelectLocale(locale, warnings);
                    var vta = AssetDatabase.LoadAssetAtPath<VisualTreeAsset>(screen);
                    if (vta == null) throw new CliException("UXML not found");
                    s_panel = ScriptableObject.CreateInstance<PanelSettings>();
                    s_panel.hideFlags = HideFlags.DontSave;
                    CopyProjectPanelSettings(s_panel, warnings);
                    s_rt = new RenderTexture(w, h, 24, RenderTextureFormat.ARGB32) { hideFlags = HideFlags.DontSave };
                    s_rt.Create();
                    s_panel.targetTexture = s_rt;
                    s_panel.clearColor = true;
                    s_panel.colorClearValue = new Color(0.07f, 0.08f, 0.1f, 1f);
                    s_panel.sortingOrder = 32000;
                    s_go = new GameObject("StudioL10nQA") { hideFlags = HideFlags.DontSave };
                    var doc = s_go.AddComponent<UIDocument>();
                    doc.panelSettings = s_panel;
                    doc.visualTreeAsset = vta;
                    s_readyFrame = Time.frameCount + 1;
                    s_stage = "substitute";
                    return;
                }
                case "substitute":
                {
                    if (Time.frameCount < s_readyFrame) return;
                    var doc = s_go != null ? s_go.GetComponent<UIDocument>() : null;
                    if (doc == null || doc.rootVisualElement == null) throw new CliException("the UIDocument did not build");
                    JObject texts = TextsFor(job, locale);
                    var sources = new Dictionary<TextElement, string>();
                    Walk(doc.rootVisualElement, ve =>
                    {
                        if (ve is TextElement te && !string.IsNullOrEmpty(te.text))
                        {
                            JToken tr = texts[te.text];
                            if (tr != null && tr.Type == JTokenType.String)
                            {
                                sources[te] = te.text;
                                te.text = (string)tr;
                            }
                        }
                    });
                    s_sources = sources;
                    s_readyFrame = Time.frameCount + 3; // layout + text generation
                    s_stage = "measure";
                    return;
                }
                case "measure":
                {
                    if (Time.frameCount < s_readyFrame) return;
                    var doc = s_go.GetComponent<UIDocument>();
                    VisualElement root = doc.rootVisualElement;
                    float scale = root.worldBound.width > 1f ? w / root.worldBound.width : 1f;
                    var elements = (JArray)job.State["elements"];
                    string res = w + "x" + h;
                    bool rtlLocale = JUtil.Bool(job.State["rtl"][locale], false);
                    Walk(root, ve =>
                    {
                        if (!(ve is TextElement te)) return;
                        if (elements.Count >= L10nCaptureCommand.MaxElements) return;
                        string text = te.text;
                        if (string.IsNullOrEmpty(text) || !te.visible || te.resolvedStyle.display == DisplayStyle.None) return;
                        Rect wb = te.worldBound;
                        if (wb.width <= 0f && wb.height <= 0f) return;
                        Rect cr = te.contentRect;
                        bool wrap = te.resolvedStyle.whiteSpace != WhiteSpace.NoWrap;
                        Vector2 pref = wrap
                            ? te.MeasureTextSize(text, cr.width, VisualElement.MeasureMode.Exactly, 0f, VisualElement.MeasureMode.Undefined)
                            : te.MeasureTextSize(text, 0f, VisualElement.MeasureMode.Undefined, 0f, VisualElement.MeasureMode.Undefined);
                        object elided = L10nCaptureCommand.Prop(te, "isElided");
                        // FontDefinition.fontAsset is read by reflection: its type is not public on every Editor version
                        object font = L10nCaptureCommand.Prop(te.resolvedStyle.unityFontDefinition, "fontAsset") ?? (object)te.resolvedStyle.unityFont;
                        if (font is UnityEngine.Object fu && fu == null) font = te.resolvedStyle.unityFont;
                        string fontName = font is UnityEngine.Object fo && fo != null ? fo.name : "";
                        var e = new JObject
                        {
                            ["screen"] = screen,
                            ["locale"] = locale,
                            ["resolution"] = res,
                            ["element"] = te.GetType().Name + (string.IsNullOrEmpty(te.name) ? "" : "#" + te.name),
                            ["text"] = text,
                            ["rect"] = L10nCaptureCommand.Rect4(new Rect(wb.x * scale, wb.y * scale, wb.width * scale, wb.height * scale)),
                            ["content"] = new JArray(Math.Round(cr.width * scale, 1), Math.Round(cr.height * scale, 1)),
                            ["preferred"] = new JArray(Math.Round(pref.x * scale, 1), Math.Round(pref.y * scale, 1)),
                            ["wrap"] = wrap,
                            ["elided"] = elided is bool b && b,
                            ["font"] = fontName,
                            ["missing"] = L10nCaptureCommand.MissingGlyphs(font, text),
                        };
                        if (s_sources != null && s_sources.TryGetValue(te, out string src)) e["sourceText"] = src;
                        if (rtlLocale) e["rtlSupport"] = false; // UI Toolkit text has no RTL shaping toggle here
                        VisualElement parent = te.hierarchy.parent;
                        if (parent != null && parent.resolvedStyle.display != DisplayStyle.None && parent.style.overflow.value == Overflow.Hidden)
                        {
                            Rect pb = parent.worldBound;
                            e["parent"] = L10nCaptureCommand.Rect4(new Rect(pb.x * scale, pb.y * scale, pb.width * scale, pb.height * scale));
                        }
                        elements.Add(e);
                    });
                    SaveShot(job, screen, locale, res, s_rt);
                    Cleanup();
                    job.State["next"] = JUtil.Int(job.State["next"], 0) + 1;
                    return;
                }
            }
        }

        static Dictionary<TextElement, string> s_sources;

        static void Walk(VisualElement ve, Action<VisualElement> f)
        {
            if (ve == null) return;
            f(ve);
            int n = ve.hierarchy.childCount;
            for (int i = 0; i < n; i++) Walk(ve.hierarchy.ElementAt(i), f);
        }

        static void CopyProjectPanelSettings(PanelSettings ps, JArray warnings)
        {
            string[] guids = AssetDatabase.FindAssets("t:PanelSettings");
            foreach (string g in guids)
            {
                var src = AssetDatabase.LoadAssetAtPath<PanelSettings>(AssetDatabase.GUIDToAssetPath(g));
                if (src == null) continue;
                ps.themeStyleSheet = src.themeStyleSheet;
                ps.scaleMode = src.scaleMode;
                ps.referenceResolution = src.referenceResolution;
                ps.screenMatchMode = src.screenMatchMode;
                ps.match = src.match;
                return;
            }
            string[] themes = AssetDatabase.FindAssets("t:ThemeStyleSheet");
            if (themes.Length > 0) ps.themeStyleSheet = AssetDatabase.LoadAssetAtPath<ThemeStyleSheet>(AssetDatabase.GUIDToAssetPath(themes[0]));
            ps.scaleMode = PanelScaleMode.ScaleWithScreenSize;
            ps.referenceResolution = new Vector2Int(1920, 1080);
            ps.match = 0.5f;
            if (themes.Length == 0 && warnings.Count < 50) warnings.Add("no PanelSettings / ThemeStyleSheet asset in the project — screens render without the default theme");
        }

        static void WriteShot(CliJobContext job, string screen, string locale, string res, Texture2D texture)
        {
            string outDir = (string)job.State["outDir"];
            Directory.CreateDirectory(outDir);
            // Persisted job and task identifiers distinguish screens with the same file name.
            int index = JUtil.Int(job.State["next"], 0);
            string name = $"{job.Id}-{index}.png";
            File.WriteAllBytes(Path.Combine(outDir, name), texture.EncodeToPNG());
            ((JArray)job.State["shots"]).Add(new JObject { ["screen"] = screen, ["locale"] = locale, ["resolution"] = res, ["png"] = (string)job.State["outRel"] + "/" + name });
        }

        static void SaveShot(CliJobContext job, string screen, string locale, string res, RenderTexture rt)
        {
            if (rt == null) return;
            RenderTexture prev = RenderTexture.active;
            var tex = new Texture2D(rt.width, rt.height, TextureFormat.RGB24, false);
            try
            {
                RenderTexture.active = rt;
                tex.ReadPixels(new Rect(0, 0, rt.width, rt.height), 0, 0, false);
                tex.Apply(false);
                WriteShot(job, screen, locale, res, tex);
            }
            finally
            {
                RenderTexture.active = prev;
                UnityEngine.Object.Destroy(tex);
            }
        }

        // ---------------------------------------------------------- uGUI / TextMeshPro scenes

        static void StepScene(CliJobContext job, JObject task)
        {
            string screen = (string)task["screen"];
            string locale = (string)task["locale"];
            var warnings = (JArray)job.State["warnings"];
            switch (s_stage)
            {
                case "setup":
                    L10nCaptureCommand.SelectLocale(locale, warnings);
                    EditorSceneManager.LoadSceneInPlayMode(screen, new LoadSceneParameters(LoadSceneMode.Single));
                    s_readyFrame = Time.frameCount + 5;
                    s_stage = "substitute";
                    return;
                case "substitute":
                {
                    if (Time.frameCount < s_readyFrame) return;
                    JObject texts = TextsFor(job, locale);
                    s_sceneSources = new Dictionary<Component, string>();
                    foreach (Component c in TextComponents())
                    {
                        string t = L10nCaptureCommand.Prop(c, "text") as string;
                        if (string.IsNullOrEmpty(t)) continue;
                        JToken tr = texts[t];
                        if (tr != null && tr.Type == JTokenType.String && L10nCaptureCommand.SetProp(c, "text", (string)tr)) s_sceneSources[c] = t;
                    }
                    Canvas.ForceUpdateCanvases();
                    s_readyFrame = Time.frameCount + 3;
                    s_stage = "measure";
                    return;
                }
                case "measure":
                {
                    if (Time.frameCount < s_readyFrame) return;
#if UNITY_6000_0_OR_NEWER
                    s_sceneCapture = new SceneCapture(EditorApplication.timeSinceStartup + 5);
                    s_stage = "capture";
                    CaptureSceneAtEndOfFrame(s_sceneCapture, job, screen, locale);
                    return;
#else
                    MeasureScene(job, screen, locale, Screen.width, Screen.height);
                    throw new CliException("Final Game frame capture requires Unity 6 or newer. Text measurements are available.");
#endif
                }
                case "capture":
                {
#if UNITY_6000_0_OR_NEWER
                    SceneCapture capture = s_sceneCapture;
                    if (!capture.Complete && EditorApplication.timeSinceStartup < capture.Deadline) return;
                    if (capture.FirstElement < 0)
                        MeasureScene(job, screen, locale, Screen.width, Screen.height);
                    if (!capture.Complete)
                        throw new CliException("Timed out waiting for the final Game frame. Open Unity's Game view and retry.");
                    if (capture.Frame == null)
                        throw new CliException(capture.Error ?? "No final Game frame was available. Open Unity's Game view and retry.");
                    string resolution = capture.Frame.width + "x" + capture.Frame.height;
                    WriteShot(job, screen, locale, resolution, capture.Frame);
                    // Game view layout coordinates can be logical pixels on high-DPI displays.
                    // Store bounds and measurements in the same pixel space as the PNG.
                    var elements = (JArray)job.State["elements"];
                    double scaleX = (double)capture.Frame.width / capture.Width;
                    double scaleY = (double)capture.Frame.height / capture.Height;
                    for (int index = capture.FirstElement; index < elements.Count; index++)
                    {
                        JToken element = elements[index];
                        element["resolution"] = resolution;
                        foreach (string key in new[] { "rect", "content", "preferred" })
                        {
                            var values = (JArray)element[key];
                            for (int axis = 0; axis < values.Count; axis++)
                                values[axis] = Math.Round((double)values[axis] * (axis % 2 == 0 ? scaleX : scaleY), 1);
                        }
                    }
                    Cleanup();
                    job.State["next"] = JUtil.Int(job.State["next"], 0) + 1;
                    return;
#else
                    throw new CliException("Final Game frame capture requires Unity 6 or newer.");
#endif
                }
            }
        }

        static void MeasureScene(CliJobContext job, string screen, string locale, int width, int height)
        {
            var elements = (JArray)job.State["elements"];
            string res = width + "x" + height;
            var corners = new Vector3[4];
            foreach (Component c in TextComponents())
            {
                if (elements.Count >= L10nCaptureCommand.MaxElements) break;
                if (!(c is Behaviour be) || !be.isActiveAndEnabled) continue;
                string text = L10nCaptureCommand.Prop(c, "text") as string;
                if (string.IsNullOrEmpty(text)) continue;
                var rt = c.transform as RectTransform;
                if (rt == null) continue;
                Canvas canvas = c.GetComponentInParent<Canvas>();
                Camera cam = canvas != null && canvas.renderMode != RenderMode.ScreenSpaceOverlay ? canvas.worldCamera : null;
                rt.GetWorldCorners(corners);
                Vector2 a = RectTransformUtility.WorldToScreenPoint(cam, corners[0]);
                Vector2 b = RectTransformUtility.WorldToScreenPoint(cam, corners[2]);
                float sx = Mathf.Abs(b.x - a.x), sy = Mathf.Abs(b.y - a.y);
                float lw = Mathf.Max(1f, rt.rect.width), lh = Mathf.Max(1f, rt.rect.height);
                float kx = sx / lw, ky = sy / lh;
                bool isTmp = c.GetType().FullName != "UnityEngine.UI.Text";
                object layout = L10nCaptureCommand.Prop(c, isTmp ? "textInfo" : "cachedTextGenerator");
                object lines = isTmp
                    ? TmpLayoutField(layout, "lineCount")
                    : L10nCaptureCommand.Prop(layout, "lineCount");
                bool elided = isTmp && HasRenderedEllipsis(c, layout);
                float pw = Convert.ToSingle(L10nCaptureCommand.Prop(c, "preferredWidth") ?? 0f);
                float ph = Convert.ToSingle(L10nCaptureCommand.Prop(c, "preferredHeight") ?? 0f);
                bool wrap = isTmp ? TmpWraps(c) : Equals(L10nCaptureCommand.Prop(c, "horizontalOverflow")?.ToString(), "Wrap");
                object font = L10nCaptureCommand.Prop(c, "font");
                var e = new JObject
                {
                    ["screen"] = screen,
                    ["locale"] = locale,
                    ["resolution"] = res,
                    ["element"] = c.GetType().Name + "#" + HierarchyPath(c.transform),
                    ["text"] = text,
                    ["rect"] = new JArray(Math.Round(Mathf.Min(a.x, b.x), 1), Math.Round(height - Mathf.Max(a.y, b.y), 1), Math.Round(sx, 1), Math.Round(sy, 1)),
                    ["content"] = new JArray(Math.Round(sx, 1), Math.Round(sy, 1)),
                    ["preferred"] = new JArray(Math.Round(pw * kx, 1), Math.Round(ph * ky, 1)),
                    ["wrap"] = wrap,
                    ["elided"] = elided,
                    ["font"] = font is UnityEngine.Object fo && fo != null ? fo.name : "",
                    ["missing"] = L10nCaptureCommand.MissingGlyphs(font, text),
                };
                if (lines is int lineCount && lineCount > 0)
                    e["renderedLines"] = lineCount;
                if (isTmp) e["rtlSupport"] = L10nCaptureCommand.Prop(c, "isRightToLeftText") is bool rtl && rtl;
                if (s_sceneSources != null && s_sceneSources.TryGetValue(c, out string src)) e["sourceText"] = src;
                elements.Add(e);
            }
        }

        static object TmpLayoutField(object owner, string name)
        {
            return owner?.GetType().GetField(name, BindingFlags.Public | BindingFlags.Instance)?.GetValue(owner);
        }

        static bool HasRenderedEllipsis(Component text, object layout)
        {
            // TMP can insert a horizontal ellipsis without setting isTextOverflowing.
            // Check the generated text before querying its preferred measurements.
            if (!Equals(L10nCaptureCommand.Prop(text, "overflowMode")?.ToString(), "Ellipsis")
                || !(L10nCaptureCommand.Prop(text, "isTextTruncated") is bool truncated) || !truncated
                || !(TmpLayoutField(layout, "characterInfo") is Array characters)
                || !(TmpLayoutField(layout, "characterCount") is int count))
                return false;

            // With a box too narrow for even the ellipsis, TMP truncates to an empty
            // result. Skip terminators and spaces and require a visible ellipsis.
            for (int index = Math.Min(count, characters.Length) - 1; index >= 0; index--)
            {
                object glyph = characters.GetValue(index);
                if (TmpLayoutField(glyph, "isVisible") is bool visible && visible)
                    return TmpLayoutField(glyph, "character") is char character && character == '\u2026';
            }
            return false;
        }

        static Dictionary<Component, string> s_sceneSources;

#if UNITY_6000_0_OR_NEWER
        sealed class SceneCapture
        {
            public int Width;
            public int Height;
            public int FirstElement = -1;
            public readonly double Deadline;
            public Texture2D Frame;
            public string Error;
            public bool Complete;

            public SceneCapture(double deadline)
            {
                Deadline = deadline;
            }
        }

        static SceneCapture s_sceneCapture;

        static async void CaptureSceneAtEndOfFrame(SceneCapture capture, CliJobContext job, string screen, string locale)
        {
            try
            {
                await Awaitable.EndOfFrameAsync();
                if (s_sceneCapture != capture || !EditorApplication.isPlaying) return;
                capture.Width = Screen.width;
                capture.Height = Screen.height;
                if (capture.Width <= 0 || capture.Height <= 0) return;
                capture.FirstElement = ((JArray)job.State["elements"]).Count;
                MeasureScene(job, screen, locale, capture.Width, capture.Height);
                capture.Frame = ScreenCapture.CaptureScreenshotAsTexture(1);
            }
            catch (Exception e)
            {
                capture.Error = "Could not capture the final Game frame. " + e.Message;
            }
            finally
            {
                capture.Complete = true;
            }
        }
#endif

        static IEnumerable<Component> TextComponents()
        {
            foreach (string name in new[] { "UnityEngine.UI.Text", "TMPro.TMP_Text" })
            {
                Type t = L10nCaptureCommand.FindType(name);
                foreach (UnityEngine.Object o in L10nCaptureCommand.FindAll(t))
                {
                    if (o is Component c) yield return c;
                }
            }
        }

        static bool TmpWraps(Component c)
        {
            object mode = L10nCaptureCommand.Prop(c, "textWrappingMode");
            if (mode != null) return mode.ToString() != "NoWrap" && mode.ToString() != "PreserveWhitespaceNoWrap";
            return L10nCaptureCommand.Prop(c, "enableWordWrapping") is bool b && b;
        }

        static string HierarchyPath(Transform t)
        {
            var parts = new List<string>();
            for (Transform x = t; x != null && parts.Count < 8; x = x.parent) parts.Add(x.name);
            parts.Reverse();
            return string.Join("/", parts);
        }

        static void Cleanup()
        {
            if (s_go != null) UnityEngine.Object.Destroy(s_go);
            if (s_panel != null) UnityEngine.Object.Destroy(s_panel);
            if (s_rt != null)
            {
                s_rt.Release();
                UnityEngine.Object.Destroy(s_rt);
            }
            s_go = null;
            s_panel = null;
            s_rt = null;
            s_sources = null;
            s_sceneSources = null;
#if UNITY_6000_0_OR_NEWER
            if (s_sceneCapture?.Frame != null) UnityEngine.Object.Destroy(s_sceneCapture.Frame);
            s_sceneCapture = null;
#endif
            s_task = -1;
        }

        public void Abort(CliJobContext job, string reason)
        {
            Cleanup();
            if (EditorApplication.isPlaying) EditorApplication.ExitPlaymode();
            PlayModeHelper.RestoreStartScene(job);
        }
    }
}
