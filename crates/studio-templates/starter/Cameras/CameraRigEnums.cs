namespace Game.Starter.Cameras
{
    // Same order as studio-core/src/camera_rig.rs (the bridge writes these as integers).

    public enum CameraRigKind
    {
        ThirdPerson,
        FirstPerson,
        TopDown,
        Isometric,
        SideScroller,
        LockOn,
        Aim,
        Cinematic,
    }

    public enum CameraNoise
    {
        None,
        Handheld,
        Strong,
    }

    public enum CameraBlendStyle
    {
        Cut,
        EaseInOut,
        EaseIn,
        EaseOut,
        Linear,
    }
}
