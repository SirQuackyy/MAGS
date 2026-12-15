using UnityEngine;
using UnityEngine.InputSystem;

public sealed class PierWalk : MonoBehaviour
{
    bool rang;
    volatile bool audible;
    bool logged;
    // This setting belongs to our throwaway player only. The bridge must
    // never override the attached project's background policy.
    void Awake() => Application.runInBackground = true;
    void OnAudioFilterRead(float[] samples, int channels)
    {
        if (audible) return;
        foreach (var sample in samples)
            if (sample > .001f || sample < -.001f) { audible = true; break; }
    }
    void Update()
    {
        if (audible && !logged) { logged = true; Debug.Log("MAGS_LAB_AUDIO nonzero"); }
    }

    void FixedUpdate()
    {
        float movement = Keyboard.current?.wKey.isPressed == true ? 1 : 0;
        movement += Gamepad.current?.leftStick.ReadValue().y ?? 0;
        GetComponent<Rigidbody>().MovePosition(transform.position + Vector3.forward * (movement*Time.fixedDeltaTime*3));
    }

    void OnTriggerEnter(Collider hit)
    {
        if (rang || hit.name != "Bell") return;
        rang = true;
        var clip = AudioClip.Create("Bell",22050,1,44100,false);
        var samples = new float[22050];
        for(int i=0;i<samples.Length;i++) samples[i] = .08f*Mathf.Sin(i*.1254f)*Mathf.Exp(-i/5000f);
        clip.SetData(samples,0);
        GetComponent<AudioSource>().PlayOneShot(clip);
        Debug.Log("MAGS_LAB_TRIGGER 1");
    }

    void OnGUI() => GUI.Box(new Rect(20,20,240,44), rang ? "Pier bell   1 / 1" : "Walk forward   W");
}
