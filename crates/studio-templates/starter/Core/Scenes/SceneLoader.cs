using System;
using System.Collections;
using UnityEngine;
using UnityEngine.SceneManagement;

namespace Game.Starter
{
    /// <summary>
    /// Async scene loads behind a fade to colour. <c>SceneLoader.Load("Level2")</c> from anywhere;
    /// scenes must be in Build Settings. Survives scene loads.
    /// </summary>
    [DisallowMultipleComponent]
    public sealed class SceneLoader : MonoBehaviour
    {
        [SerializeField, Min(0f)] float fadeSeconds = 0.35f;
        [SerializeField] Color fadeColor = Color.black;

        public static SceneLoader Instance { get; private set; }

        /// <summary>Raised after a scene finished loading and the fade-in started.</summary>
        public static event Action<string> SceneLoaded;

        float _alpha;
        bool _loading;

        public static bool IsLoading => Instance != null && Instance._loading;

        public static SceneLoader EnsureExists()
        {
            if (Instance != null) return Instance;
            return new GameObject("SceneLoader").AddComponent<SceneLoader>();
        }

        /// <summary>Fades out, loads <paramref name="sceneName"/> asynchronously, fades back in.</summary>
        public static void Load(string sceneName)
        {
            SceneLoader loader = EnsureExists();
            if (loader._loading) return;
            loader.StartCoroutine(loader.LoadRoutine(sceneName));
        }

        /// <summary>Reloads the active scene (handy for "retry").</summary>
        public static void ReloadCurrent()
        {
            Load(SceneManager.GetActiveScene().name);
        }

        void Awake()
        {
            if (Instance != null && Instance != this)
            {
                Destroy(gameObject);
                return;
            }
            Instance = this;
            if (transform.parent == null) DontDestroyOnLoad(gameObject);
        }

        void OnDestroy()
        {
            if (Instance == this) Instance = null;
        }

        IEnumerator LoadRoutine(string sceneName)
        {
            _loading = true;
            yield return FadeTo(1f);
            AsyncOperation op = SceneManager.LoadSceneAsync(sceneName);
            if (op == null)
            {
                Debug.LogError($"[SceneLoader] '{sceneName}' is not in Build Settings");
            }
            else
            {
                while (!op.isDone) yield return null;
            }
            Time.timeScale = 1f;
            Action<string> handlers = SceneLoaded;
            if (handlers != null) handlers(sceneName);
            yield return FadeTo(0f);
            _loading = false;
        }

        IEnumerator FadeTo(float target)
        {
            float start = _alpha;
            float t = 0f;
            while (t < fadeSeconds)
            {
                t += Time.unscaledDeltaTime;
                _alpha = Mathf.Lerp(start, target, t / fadeSeconds);
                yield return null;
            }
            _alpha = target;
        }

        void OnGUI()
        {
            if (_alpha <= 0f) return;
            GUI.depth = -1000;
            Color previous = GUI.color;
            GUI.color = new Color(fadeColor.r, fadeColor.g, fadeColor.b, _alpha);
            GUI.DrawTexture(new Rect(0, 0, Screen.width, Screen.height), Texture2D.whiteTexture);
            GUI.color = previous;
        }
    }
}
