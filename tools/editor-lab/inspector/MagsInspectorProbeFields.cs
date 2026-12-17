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
}
