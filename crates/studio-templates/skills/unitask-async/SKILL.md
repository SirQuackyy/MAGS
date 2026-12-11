---
name: unitask-async
description: MUST use for any asynchronous gameplay or loading code in this Unity project when the [capabilities.unitask] capability is on (com.cysharp.unitask 2.5.11) — replacing coroutines and Task with UniTask/UniTaskVoid, delays and frame waits on the PlayerLoop, cancellation tied to object lifetime, WhenAll/WhenAny, awaiting AsyncOperation/UnityWebRequest/Addressables, and thread switching. Never write `async void` or new IEnumerator coroutines while it is on. Not for Burst/Jobs code.
---

# UniTask (com.cysharp.unitask 2.5.11)

`using Cysharp.Threading.Tasks;` and reference the **`UniTask`** asmdef. Code lives in
`Assets/_Project/Scripts/**`; tests in `Assets/_Project/Tests/**`.

## Rules

1. **Return types:** `async UniTask` / `async UniTask<T>` for anything awaitable;
   `async UniTaskVoid` only for fire-and-forget entry points, called with `.Forget()`.
   Never `async void` (it runs outside UniTask and swallows ordering) — for events use
   `UniTask.Action(async () => …)` / `UniTask.UnityAction(async () => …)`.
2. **Always cancellable.** Every async method takes `CancellationToken ct` and passes it on.
   In MonoBehaviours use `destroyCancellationToken` (Unity 2022.2+) or
   `this.GetCancellationTokenOnDestroy()`; app-wide work uses `Application.exitCancellationToken`.
   Link tokens with `CancellationTokenSource.CreateLinkedTokenSource(a, b)` when an operation must
   stop on either.
3. **Await once.** A `UniTask` can be awaited only once. Store `UniTask.Lazy(…)` or call `.Preserve()`
   when several callers need the same result.
4. **Waiting** (replace `yield return …`):
   `await UniTask.Yield(ct)` / `UniTask.NextFrame(ct)`; `UniTask.DelayFrame(n, cancellationToken: ct)`;
   `UniTask.Delay(TimeSpan.FromSeconds(s), ignoreTimeScale: false, cancellationToken: ct)` — use
   `ignoreTimeScale: true` for UI/pause menus; `UniTask.WaitUntil(() => cond, cancellationToken: ct)`;
   `UniTask.WaitUntilValueChanged(target, x => x.value)`;
   `UniTask.Yield(PlayerLoopTiming.FixedUpdate, ct)` instead of `WaitForFixedUpdate`.
5. **Unity async ops:** `await op` works for `AsyncOperation`, `ResourceRequest`,
   `UnityWebRequestAsyncOperation`, `AssetBundleRequest` …; add cancellation/progress with
   `.WithCancellation(ct)` or `.ToUniTask(progress, PlayerLoopTiming.Update, ct)`.
6. **Parallel:** `var (a, b) = await UniTask.WhenAll(LoadA(ct), LoadB(ct));` (value tuples);
   `UniTask.WhenAny` for races / timeouts.
7. **Threads:** `await UniTask.SwitchToThreadPool();` for pure CPU work, then
   `await UniTask.SwitchToMainThread();` before touching any `UnityEngine.Object`.
8. **Cancellation is not an error:** catch `OperationCanceledException` at the entry point (or use
   `.SuppressCancellationThrow()` in hot paths, which returns `(bool IsCanceled, T Result)`); never log
   it as a failure.
9. Don't capture `this` in long-lived lambdas without a token; don't start work in `Awake` that outlives
   the object without `destroyCancellationToken`.

## Pattern

```csharp
public sealed class DoorOpener : MonoBehaviour
{
    [SerializeField] float openSeconds = 0.6f;

    public async UniTask OpenAsync(CancellationToken ct)
    {
        using var cts = CancellationTokenSource.CreateLinkedTokenSource(ct, destroyCancellationToken);
        var token = cts.Token;
        float t = 0f;
        while (t < openSeconds)
        {
            t += Time.deltaTime;
            transform.localRotation = Quaternion.Euler(0f, 90f * (t / openSeconds), 0f);
            await UniTask.Yield(PlayerLoopTiming.Update, token);
        }
    }

    void OnTriggerEnter(Collider other) => OpenAsync(destroyCancellationToken).Forget();
}
```

## Tests

UniTask works in Unity Test Framework: `[UnityTest] public IEnumerator X() => UniTask.ToCoroutine(async () => { … });`.

## Verify

1. `unity_compile` → 0 errors (asmdef references `UniTask`); no `async void` (`grep -rn "async void" Assets/_Project/Scripts` must be empty).
2. Play-mode test for cancellation: destroy the object mid-await → no exceptions in `unity_console`.
3. `unity_profiler_gate` for hot paths (UniTask should not allocate per frame in steady state).
