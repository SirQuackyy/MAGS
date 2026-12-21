#if UNITY_EDITOR
using System.IO;
using System.Linq;
using NUnit.Framework;
using UnityEditor;
using UnityEditor.SceneManagement;
using UnityEngine;
using UnityEngine.Playables;
using UnityEngine.SceneManagement;
using UnityEngine.Timeline;

// This assembly exists only in a marked North Pier lab. Read the imported
// Timeline and scene bindings independently of the command's reported counts.
public sealed class TimelineReadbackTests
{
    const string Folder = "Assets/_Project/Cutscenes/MagsPierCues/";
    const string ScenePath = "Assets/North Pier.unity";
    const string TimelinePath = Folder + "MagsPierCues.playable";
    const string RootName = "Cutscene_MagsPierCues";
    TimelineAsset timeline;

    [SetUp]
    public void LoadTimeline()
    {
        Assert.IsTrue(File.Exists(".mags-disposable") && File.Exists(".mags-timeline-issued"));
        timeline = AssetDatabase.LoadAssetAtPath<TimelineAsset>(TimelinePath);
        Assert.IsNotNull(timeline);
        Assert.AreEqual(5.4, timeline.duration, 0.00001);
    }

    [Test]
    public void ImportedAudioKeepsExactStartDurationAndSource()
    {
        var lanes = timeline.GetOutputTracks().OfType<AudioTrack>().ToArray();
        Assert.AreEqual(2, lanes.Length, "Overlapping dialogue must occupy different tracks");
        var clips = lanes.SelectMany(t => t.GetClips()).OrderBy(c => c.start).ToArray();
        Assert.AreEqual(2, clips.Length);
        CheckClip(clips[0], "beacon_lit", "Bell", 2.517, 1.0, 44100);
        CheckClip(clips[1], "reply", "Reply", 2.917, 0.75, 48000);
    }

    static void CheckClip(TimelineClip cue, string line, string file, double start, double duration, int hz)
    {
        Assert.AreEqual(line, cue.displayName);
        Assert.AreEqual(start, cue.start, 0.00001);
        Assert.AreEqual(duration, cue.duration, 0.00005);
        var source = ((AudioPlayableAsset)cue.asset).clip;
        Assert.IsNotNull(source);
        Assert.AreEqual("Assets/MagsPierCues/" + file + ".wav", AssetDatabase.GetAssetPath(source));
        Assert.AreEqual(hz, source.frequency);
    }

    [Test]
    public void SimultaneousLineAndSignalSurviveTheBuild()
    {
        var track = timeline.GetOutputTracks().OfType<SignalTrack>().Single();
        var cues = track.GetMarkers().OfType<SignalEmitter>().ToDictionary(
            marker => AssetDatabase.GetAssetPath(marker.asset), marker => marker.time);
        Assert.AreEqual(3, cues.Count);
        Assert.AreEqual(2.517, cues[Folder + "Signals/Line.beacon_lit.signal"], 0.00001);
        Assert.AreEqual(2.517, cues[Folder + "Signals/Light.signal"], 0.00001);
        Assert.AreEqual(2.917, cues[Folder + "Signals/Line.reply.signal"], 0.00001);
    }

    [Test]
    public void SceneDirectorBindsBothAudioSourcesAndTheSignalReceiver()
    {
        var scene = SceneManager.GetSceneByPath(ScenePath);
        bool preview = !scene.IsValid() || !scene.isLoaded;
        if (preview) scene = EditorSceneManager.OpenPreviewScene(ScenePath);
        try
        {
            var root = scene.GetRootGameObjects().Single(g => g.name == RootName);
            var director = root.GetComponent<PlayableDirector>();
            Assert.IsNotNull(director);
            Assert.AreEqual(timeline, director.playableAsset);
            Assert.IsFalse(director.playOnAwake);
            var lanes = timeline.GetOutputTracks().OfType<AudioTrack>().ToArray();
            var bound = lanes.Select(track => director.GetGenericBinding(track) as AudioSource).ToArray();
            Assert.AreEqual(2, bound.Distinct().Count());
            Assert.IsTrue(bound.All(a => a && !a.playOnAwake && a.transform.IsChildOf(root.transform)));
            var signals = timeline.GetOutputTracks().OfType<SignalTrack>().Single();
            var receiver = root.GetComponent<SignalReceiver>();
            Assert.IsNotNull(receiver);
            Assert.AreEqual(receiver, director.GetGenericBinding(signals));
        }
        finally
        {
            if (preview) EditorSceneManager.ClosePreviewScene(scene);
        }
    }
}
#endif
