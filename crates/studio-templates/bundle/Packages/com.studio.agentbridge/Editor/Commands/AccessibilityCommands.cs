using System;
using System.Collections.Generic;
using System.Reflection;
using Newtonsoft.Json.Linq;
using UnityEditor;
using UnityEngine;
using UnityEngine.UIElements;

namespace Studio.AgentBridge
{
    /// <summary>
    /// Accessibility support (0.6.0): lists every visible text element of the open scene(s)
    /// with its colours, font size and screen rectangle so the studio can check WCAG contrast
    /// (declared colours, and the pixels of a screenshot taken right after) and minimum sizes.
    /// uGUI <c>Text</c> and TextMeshPro are read by reflection, so neither package is required.
    /// </summary>
    internal static class AccessibilityCommands
    {
        const float VisibleAlpha = 0.05f;

        [CliCommand("ui_colors_dump", AllowWhilePlaying = true,
            Description = "List visible uGUI / TextMeshPro / UI Toolkit text with colours, font size and screen rects (accessibility audit).")]
        public static object Run(JObject args)
        {
            int max = Math.Max(1, Math.Min(5000, CliArgs.Int(args, "maxElements", 500)));
            var elements = new JArray();
            var notes = new JArray();
            int screenW = Math.Max(1, Screen.width);
            int screenH = Math.Max(1, Screen.height);
            if (!EditorApplication.isPlaying)
                notes.Add("edit mode: runtime-built UI and UI Toolkit layouts may be missing; run in Play Mode for full coverage");

            Type graphicType = Type.GetType("UnityEngine.UI.Graphic, UnityEngine.UI", false);
            Type legacyText = Type.GetType("UnityEngine.UI.Text, UnityEngine.UI", false);
            Type tmpText = Type.GetType("TMPro.TMP_Text, Unity.TextMeshPro", false);
            if (legacyText != null) DumpGraphicText(legacyText, "ugui", graphicType, legacyText, tmpText, screenH, elements, max);
            else notes.Add("uGUI (com.unity.ugui) not loaded: uGUI Text skipped");
            if (tmpText != null) DumpGraphicText(tmpText, "tmp", graphicType, legacyText, tmpText, screenH, elements, max);
            DumpUiToolkit(screenW, screenH, elements, max, notes);
            if (elements.Count >= max) notes.Add("truncated at maxElements=" + max);

            return new JObject
            {
                ["screen"] = new JArray(screenW, screenH),
                ["isPlaying"] = EditorApplication.isPlaying,
                ["elements"] = elements,
                ["notes"] = notes,
            };
        }

        static void DumpGraphicText(Type textType, string source, Type graphicType, Type legacyText, Type tmpText,
            int screenH, JArray elements, int max)
        {
#if UNITY_6000_7_OR_NEWER
            // 6000.7 made the FindObjectsSortMode overloads obsolete (an error under our CS0618 policy).
            UnityEngine.Object[] found = UnityEngine.Object.FindObjectsByType(textType, FindObjectsInactive.Exclude);
#else
            UnityEngine.Object[] found = UnityEngine.Object.FindObjectsByType(textType, FindObjectsInactive.Exclude, FindObjectsSortMode.None);
#endif
            PropertyInfo textProp = textType.GetProperty("text");
            PropertyInfo colorProp = textType.GetProperty("color");
            PropertyInfo sizeProp = textType.GetProperty("fontSize");
            PropertyInfo styleProp = textType.GetProperty("fontStyle");
            foreach (UnityEngine.Object o in found)
            {
                if (elements.Count >= max) return;
                if (!(o is Behaviour b) || !b.isActiveAndEnabled) continue;
                string text = SafeGet(textProp, o) as string;
                if (string.IsNullOrWhiteSpace(text)) continue;
                object colorObj = SafeGet(colorProp, o);
                Color fg = colorObj is Color c ? c : Color.white;
                fg.a *= GroupAlpha(b.transform);
                if (fg.a < VisibleAlpha) continue;

                double fontSize = Convert.ToDouble(SafeGet(sizeProp, o) ?? 0);
                object style = SafeGet(styleProp, o);
                bool bold = false;
                if (style != null)
                {
                    // UnityEngine.FontStyle.Bold = 1, BoldAndItalic = 3; TMPro.FontStyles.Bold = 1 (flags)
                    int s = Convert.ToInt32(style);
                    bold = (s & 1) != 0;
                }

                string bgSource;
                Color? bg = UguiBackground(b.transform, graphicType, legacyText, tmpText, out bgSource);
                elements.Add(new JObject
                {
                    ["source"] = source,
                    ["path"] = JsonValue.HierarchyPath(b.transform),
                    ["text"] = Trim(text),
                    ["fg"] = Hex(fg),
                    ["bg"] = bg.HasValue ? (JToken)Hex(bg.Value) : JValue.CreateNull(),
                    ["bgSource"] = bgSource,
                    ["fontSize"] = Math.Round(fontSize, 2),
                    ["bold"] = bold,
                    ["screenRect"] = ScreenRect(b.transform as RectTransform, screenH),
                });
            }
        }

        static object SafeGet(PropertyInfo p, object o)
        {
            if (p == null) return null;
            try
            {
                return p.GetValue(o, null);
            }
            catch (Exception)
            {
                return null;
            }
        }

        static float GroupAlpha(Transform t)
        {
            float a = 1f;
            foreach (CanvasGroup g in t.GetComponentsInParent<CanvasGroup>())
            {
                a *= g.alpha;
                if (g.ignoreParentGroups) break;
            }
            return a;
        }

        static bool IsText(Component c, Type legacyText, Type tmpText)
        {
            Type t = c.GetType();
            return (legacyText != null && legacyText.IsAssignableFrom(t)) || (tmpText != null && tmpText.IsAssignableFrom(t));
        }

        /// <summary>
        /// Nearest opaque-ish non-text Graphic behind the text: earlier siblings whose rect
        /// contains the text's centre (drawn first = behind), then the parent, walking up.
        /// </summary>
        static Color? UguiBackground(Transform text, Type graphicType, Type legacyText, Type tmpText, out string source)
        {
            source = "scene";
            if (graphicType == null) return null;
            Vector3 centre = text is RectTransform rt ? rt.TransformPoint(rt.rect.center) : text.position;
            Transform level = text;
            while (level != null)
            {
                Transform parent = level.parent;
                if (parent != null)
                {
                    for (int i = level.GetSiblingIndex() - 1; i >= 0; i--)
                    {
                        Transform sib = parent.GetChild(i);
                        if (!sib.gameObject.activeInHierarchy || !(sib is RectTransform srt) || !Contains(srt, centre)) continue;
                        Color? c = GraphicColor(sib, graphicType, legacyText, tmpText, out string s);
                        if (c.HasValue)
                        {
                            source = s;
                            return c;
                        }
                    }
                    Color? pc = GraphicColor(parent, graphicType, legacyText, tmpText, out string ps);
                    if (pc.HasValue)
                    {
                        source = ps;
                        return pc;
                    }
                }
                if (parent != null && parent.GetComponent<Canvas>() != null && parent.GetComponent<Canvas>().isRootCanvas) break;
                level = parent;
            }
            return null;
        }

        static Color? GraphicColor(Transform t, Type graphicType, Type legacyText, Type tmpText, out string source)
        {
            source = null;
            Component g = t.GetComponent(graphicType);
            if (g == null || IsText(g, legacyText, tmpText) || !(g is Behaviour b) || !b.isActiveAndEnabled) return null;
            object colorObj = SafeGet(graphicType.GetProperty("color"), g);
            if (!(colorObj is Color c)) return null;
            c.a *= GroupAlpha(t);
            if (c.a < VisibleAlpha) return null;
            source = g.GetType().Name.ToLowerInvariant(); // image, rawimage, …
            return c;
        }

        static bool Contains(RectTransform rt, Vector3 worldPoint)
        {
            var corners = new Vector3[4];
            rt.GetWorldCorners(corners);
            float minX = Mathf.Min(corners[0].x, corners[2].x), maxX = Mathf.Max(corners[0].x, corners[2].x);
            float minY = Mathf.Min(corners[0].y, corners[2].y), maxY = Mathf.Max(corners[0].y, corners[2].y);
            return worldPoint.x >= minX && worldPoint.x <= maxX && worldPoint.y >= minY && worldPoint.y <= maxY;
        }

        /// <summary>[x, y, w, h] in screen pixels, top-left origin; null when unknown.</summary>
        static JToken ScreenRect(RectTransform rt, int screenH)
        {
            if (rt == null) return JValue.CreateNull();
            Canvas canvas = rt.GetComponentInParent<Canvas>();
            if (canvas == null) return JValue.CreateNull();
            Canvas root = canvas.rootCanvas;
            Camera cam = root.renderMode == RenderMode.ScreenSpaceOverlay ? null : (root.worldCamera != null ? root.worldCamera : Camera.main);
            if (root.renderMode != RenderMode.ScreenSpaceOverlay && cam == null) return JValue.CreateNull();
            var corners = new Vector3[4];
            rt.GetWorldCorners(corners);
            float minX = float.MaxValue, minY = float.MaxValue, maxX = float.MinValue, maxY = float.MinValue;
            foreach (Vector3 c in corners)
            {
                Vector2 p = RectTransformUtility.WorldToScreenPoint(cam, c);
                minX = Mathf.Min(minX, p.x);
                maxX = Mathf.Max(maxX, p.x);
                minY = Mathf.Min(minY, p.y);
                maxY = Mathf.Max(maxY, p.y);
            }
            // screen space has a bottom-left origin; screenshots have a top-left one
            return new JArray(Math.Round(minX, 1), Math.Round(screenH - maxY, 1), Math.Round(maxX - minX, 1), Math.Round(maxY - minY, 1));
        }

        static void DumpUiToolkit(int screenW, int screenH, JArray elements, int max, JArray notes)
        {
#if UNITY_6000_7_OR_NEWER
            UIDocument[] docs = UnityEngine.Object.FindObjectsByType<UIDocument>(FindObjectsInactive.Exclude);
#else
            UIDocument[] docs = UnityEngine.Object.FindObjectsByType<UIDocument>(FindObjectsInactive.Exclude, FindObjectsSortMode.None);
#endif
            foreach (UIDocument doc in docs)
            {
                if (!doc.isActiveAndEnabled) continue;
                VisualElement root = doc.rootVisualElement;
                if (root == null || root.panel == null) continue;
                VisualElement panelRoot = root.panel.visualTree;
                float panelW = panelRoot.layout.width;
                float panelH = panelRoot.layout.height;
                bool scaled = panelW > 1f && panelH > 1f && !float.IsNaN(panelW) && !float.IsNaN(panelH);
                if (!scaled) notes.Add("UI Toolkit panel of '" + doc.name + "' has no layout yet (enter Play Mode)");
                float sx = scaled ? screenW / panelW : 1f;
                float sy = scaled ? screenH / panelH : 1f;
                List<TextElement> texts = root.Query<TextElement>().ToList();
                foreach (TextElement te in texts)
                {
                    if (elements.Count >= max) return;
                    if (string.IsNullOrWhiteSpace(te.text)) continue;
                    IResolvedStyle rs = te.resolvedStyle;
                    if (rs.display == DisplayStyle.None || rs.visibility == Visibility.Hidden || rs.opacity < VisibleAlpha) continue;
                    Color fg = rs.color;
                    fg.a *= rs.opacity;
                    Color? bg = null;
                    for (VisualElement p = te; p != null; p = p.parent)
                    {
                        Color c = p.resolvedStyle.backgroundColor;
                        if (c.a >= VisibleAlpha)
                        {
                            bg = c;
                            break;
                        }
                    }
                    FontStyle fs = rs.unityFontStyleAndWeight;
                    Rect wb = te.worldBound;
                    JToken rect = scaled && !float.IsNaN(wb.width)
                        ? new JArray(Math.Round(wb.x * sx, 1), Math.Round(wb.y * sy, 1), Math.Round(wb.width * sx, 1), Math.Round(wb.height * sy, 1))
                        : (JToken)JValue.CreateNull();
                    elements.Add(new JObject
                    {
                        ["source"] = "uitk",
                        ["path"] = doc.name + "/" + ElementPath(te),
                        ["text"] = Trim(te.text),
                        ["fg"] = Hex(fg),
                        ["bg"] = bg.HasValue ? (JToken)Hex(bg.Value) : JValue.CreateNull(),
                        ["bgSource"] = bg.HasValue ? "uss" : "scene",
                        ["fontSize"] = Math.Round(rs.fontSize, 2),
                        ["bold"] = fs == FontStyle.Bold || fs == FontStyle.BoldAndItalic,
                        ["screenRect"] = rect,
                    });
                }
            }
        }

        static string ElementPath(VisualElement e)
        {
            var parts = new List<string>();
            for (VisualElement p = e; p != null && parts.Count < 8; p = p.parent)
            {
                parts.Add(string.IsNullOrEmpty(p.name) ? p.GetType().Name : p.GetType().Name + "#" + p.name);
            }
            parts.Reverse();
            return string.Join("/", parts);
        }

        static string Trim(string s)
        {
            s = s.Replace('\n', ' ').Trim();
            return s.Length > 80 ? s.Substring(0, 80) : s;
        }

        static string Hex(Color c)
        {
            Color32 b = c;
            return c.a >= 0.999f
                ? "#" + b.r.ToString("X2") + b.g.ToString("X2") + b.b.ToString("X2")
                : "#" + b.r.ToString("X2") + b.g.ToString("X2") + b.b.ToString("X2") + b.a.ToString("X2");
        }
    }
}
