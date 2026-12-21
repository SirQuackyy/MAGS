#if UNITY_EDITOR
using System;
using System.Collections;
using System.Linq;
using NUnit.Framework;
using UnityEditor;
using UnityEditor.SceneManagement;
using UnityEngine;
using UnityEngine.Playables;
using UnityEngine.SceneManagement;
using UnityEngine.TestTools;
using UnityEngine.Timeline;

public sealed partial class TimelinePlaybackTests
{
    const string Voices = "Voices";
    const double BellFrequency = 440, ReplyFrequency = 550;

    [Serializable]
    sealed class VoiceObservation
    {
        public string ticket, take;
        public int rate, silentBefore, bellAlone, bothVoices, silentAfter;
        public double bellStart, bellEnd, replyStart, replyEnd, bellPeak, replyPeak, quietPeak;
    }

    [UnityTest]
    public IEnumerator SavedTimelineVoicesReachTheListener()
    {
        string ticket = Ticket();
        const string path = "Assets/North Pier.unity";
        Assert.That(FileReady(ticket) && !SceneManager.GetSceneByPath(path).isLoaded && !AudioListener.pause);
        yield return EditorSceneManager.LoadSceneAsyncInPlayMode(path, new LoadSceneParameters(LoadSceneMode.Additive));
        loaded = SceneManager.GetSceneByPath(path);
        Assert.That(loaded.IsValid() && loaded.isLoaded);
        var director = loaded.GetRootGameObjects().Single(o => o.name == "Cutscene_MagsPierCues").GetComponent<PlayableDirector>();
        var timeline = (TimelineAsset)director.playableAsset;
        Assert.That(AssetDatabase.GetAssetPath(timeline), Is.EqualTo("Assets/_Project/Cutscenes/MagsPierCues/MagsPierCues.playable"));
        Assert.That(!director.playOnAwake && director.timeUpdateMode == DirectorUpdateMode.GameTime);
        var takes = timeline.GetOutputTracks().OfType<AudioTrack>().SelectMany(track =>
            track.GetClips().Select(clip => (track, clip))).ToArray();
        Assert.That(takes.Length, Is.EqualTo(2));
        var bell = takes.Single(t => t.clip.displayName == "beacon_lit");
        var reply = takes.Single(t => t.clip.displayName == "reply");
        var bellSource = director.GetGenericBinding(bell.track) as AudioSource;
        var replySource = director.GetGenericBinding(reply.track) as AudioSource;
        Assert.That(bellSource && replySource && bellSource != replySource &&
            bellSource.isActiveAndEnabled && replySource.isActiveAndEnabled);
        Assert.That(AssetDatabase.GetAssetPath(((AudioPlayableAsset)bell.clip.asset).clip), Is.EqualTo("Assets/MagsPierCues/Bell.wav"));
        Assert.That(AssetDatabase.GetAssetPath(((AudioPlayableAsset)reply.clip.asset).clip), Is.EqualTo("Assets/MagsPierCues/Reply.wav"));
        Assert.That(bell.clip.start, Is.EqualTo(2.517).Within(TickTolerance));
        Assert.That(reply.clip.start, Is.EqualTo(2.917).Within(TickTolerance));
        var observation = new VoiceObservation { ticket = ticket, take = Voices, rate = AudioSettings.outputSampleRate,
            bellStart = bell.clip.start, bellEnd = bell.clip.end, replyStart = reply.clip.start, replyEnd = reply.clip.end };
        Assert.That(observation.rate, Is.InRange(22050, 192000));
        Assert.That(observation.bellEnd, Is.EqualTo(3.517).Within(TickTolerance));
        Assert.That(observation.replyEnd, Is.EqualTo(3.667).Within(TickTolerance));

        // Read only the listener's real mixed output. The fixture never plays
        // either source directly or changes the Editor's system output or volume.
        var samples = new float[2048];
        var deadline = Time.realtimeSinceStartupAsDouble + 12;
        director.Play();
        while (director.time < 4.15)
        {
            yield return null;
            Assert.That(Time.realtimeSinceStartupAsDouble, Is.LessThan(deadline), "The Director did not advance.");
            var time = director.time;
            if (time < 1.9 || time >= 4.15) continue;
            AudioListener.GetOutputData(samples, 0);
            var low = Magnitude(samples, BellFrequency, observation.rate);
            var high = Magnitude(samples, ReplyFrequency, observation.rate);
            var peak = Math.Max(low, high);
            if (time < 2.40 || time > 3.87)
            {
                observation.quietPeak = Math.Max(observation.quietPeak, peak);
                if (time < 2.40) observation.silentBefore++;
                else observation.silentAfter++;
            }
            else if (time > 2.67 && time < 2.86 && low > .008 && high < low / 4)
            {
                observation.bellPeak = Math.Max(observation.bellPeak, low);
                observation.bellAlone++;
            }
            else if (time > 3.06 && time < 3.46 && low > .008 && high > .008)
            {
                observation.bellPeak = Math.Max(observation.bellPeak, low);
                observation.replyPeak = Math.Max(observation.replyPeak, high);
                observation.bothVoices++;
            }
        }
        director.Stop();
        WriteOnce(Voices + ".json", JsonUtility.ToJson(observation));
        Assert.That(observation.silentBefore, Is.GreaterThan(1));
        Assert.That(observation.silentAfter, Is.GreaterThan(1));
        Assert.That(observation.quietPeak, Is.LessThan(.0015));
        Assert.That(observation.bellAlone, Is.GreaterThan(1), "The first stem never reached the listener alone.");
        Assert.That(observation.bothVoices, Is.GreaterThan(1), "The saved Timeline did not mix both stems.");
    }

    static bool FileReady(string ticket) => Application.isPlaying && Time.timeScale > 0 &&
        System.IO.File.ReadAllText(Evidence + "ready") == ticket;

    static double Magnitude(float[] samples, double frequency, int rate)
    {
        double real = 0, imaginary = 0;
        double omega = 2 * Math.PI * frequency / rate;
        for (int index = 0; index < samples.Length; ++index)
        {
            double window = .5 - .5 * Math.Cos(2 * Math.PI * index / (samples.Length - 1));
            var sample = samples[index] * window;
            real += sample * Math.Cos(omega * index);
            imaginary += sample * Math.Sin(omega * index);
        }
        return 4 * Math.Sqrt(real * real + imaginary * imaginary) / samples.Length;
    }
}
#endif
