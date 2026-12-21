// Opt-in runtime component for the disposable North Pier Inspector tests.
// This file belongs outside Assets/Tests, in the clone's Assets directory.
using UnityEngine;

public sealed class MagsInspectorProbeFields : MonoBehaviour
{
    public sbyte signedByte = -1;
    public byte channel = 21;
    public short altitude = 5;
    public ushort count = 17;
    public uint serial = 37;
    public long score = -42;
    public ulong identifier = 9007199254740993UL;
    public double seconds = 0.5;
    public BoundsInt cells = new BoundsInt(-2, 3, 4, 5, 6, 7);
    [Min(2)] public long limited = 7;
    public ulong[] identifiers = { 7UL };
    [HideInInspector] public ulong hidden = 7;
    public int untouched = 43;

    public enum Route { Start = 3, First = 8, Second = 21, Last = 144 }
    [System.Flags] public enum Audience { None = 0, Local = 1, Remote = 4, High = int.MinValue }
    public Route route = Route.Start;
    public Audience audience = Audience.Local;
    public Audience audiencePair = Audience.Local | Audience.High;
    [System.Flags] public enum Combined { None = 0, First = 1, Second = 2, Both = 3 }
    [System.Flags] public enum Alias { None = 0, First = 1, AlsoFirst = 1 }
    [System.Flags] public enum Narrow : byte { None = 0, First = 1 }
    [System.Flags] public enum Mixed {
        None = 0, HighPair = int.MinValue | 4, First = 1, Second = 4,
        Both = First | Second, High = int.MinValue
    }
    [System.Flags] public enum Incomplete { None = 0, First = 1, Other = 3 }
    [System.Flags] public enum CatchAll { First = 1, Second = 2, All = -1 }
    [System.Flags] public enum Repeated { First = 1, Second = 2, Both = 3, Pair = 3 }
    public Combined composite = Combined.Both;
    public Mixed mixed = (Mixed)(int.MinValue | 8 | 1);
    public Incomplete incomplete = Incomplete.First;
    public CatchAll catchAll = CatchAll.First;
    public Repeated repeated = Repeated.Both;
    public Alias duplicate = Alias.First;
    public Narrow narrow = Narrow.First;

    public Quaternion facing = Quaternion.identity;
    public Quaternion[] poses = { Quaternion.identity };
    public Vector4 unrelated = new Vector4(0, 0, 0, 1);
    [HideInInspector] public Quaternion hiddenFacing = Quaternion.identity;
    public Quaternion zeroFacing = new Quaternion(0, 0, 0, 0);

#if UNITY_6000_0_OR_NEWER
    public RenderingLayerMask effects = 0x80000001u;
    public RenderingLayerMask lighting = 0x80000001u;
    public RenderingLayerMask[] passes = { 0x80000001u };
    [HideInInspector] public RenderingLayerMask hiddenEffects = 0x80000001u;
    [Tooltip("Use Unity for attributed fields")] public RenderingLayerMask specialEffects = 0x80000001u;
#endif

    public int[] checkpoints = { 0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13 };
    [UnityEngine.Serialization.FormerlySerializedAs("oldGains"), SerializeField] float[] gains = { .75f, .25f };
    public bool[] gates = { false, true };
    public Vector2[] offsets = { Vector2.one };
    public System.Collections.Generic.List<Vector3> waypoints =
        new System.Collections.Generic.List<Vector3> { Vector3.zero, Vector3.one };
    public Vector4[] weights = { Vector4.zero };
    [Tooltip("Use Unity for attributed collections.")] public int[] specialItems = { 4, 5 };
    [HideInInspector] public int[] secretItems = { 6, 7 };
    public Hash128 contentDigest = new Hash128(1u, 2u, 3u, 4u);

    [System.Serializable]
    public sealed class ManagedLink
    {
        public int count;
        [SerializeReference] public ManagedLink next;
        [SerializeReference] public ManagedLink alias;
        [HideInInspector] public int privateCount = 9123;
    }

    [SerializeReference] public ManagedLink managedRoot;
    [SerializeReference] public ManagedLink emptyReference;
}
