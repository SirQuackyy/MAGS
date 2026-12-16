# Film a workflow

In MAGS 45 open **Workflows** and choose a desktop workflow or a synced cloud workflow. **Film devlog** makes a private preview of the selected work as it stands. **Narrate…** asks for confirmation before sending the script to ElevenLabs. **Show video** opens the export folder. Each request makes a separate cut and keeps your earlier exports. The workflow can continue during a render.

On Companion 45, choose the same workspace, open **Workflows** and select the workflow. Expand **Devlog video**. For a shared cloud workflow, choose **Render on** to select a connected computer. A desktop workflow already belongs to a particular computer. Choose **Film devlog preview** or **Render with ElevenLabs…** and confirm. When the movie arrives, choose **Watch**. **Share video** opens the iPhone share sheet. You can play a synced cut after its desktop goes offline. To make a new cut, open the updated desktop and wait for its project to sync.

## What the movie shows

The writer uses the workflow’s title, goal, task outcomes, attempts and short excerpts of available summaries and checkpoints. It can choose a player problem, an awkward moment or a failed experiment to explain. A plan without results gets a planning video. The local fallback uses the same evidence when the writing session is unavailable. Review the script, jokes and any technical claims before publishing.

A devlog is a rendered reconstruction. The cursor, typed pseudocode, scene editor, animated characters and cutaways are illustrative. The movie does not record your screen, keyboard, microphone or gameplay. Progress and log inserts are taken from the selected workflow snapshot. A finished task can still require integration and testing.

The export includes the MP4, eight separate clips in the shots folder, a script, subtitles, a storyboard and an edit timeline. The timeline carries dialogue, shot labels, keyboard events and available speech timings. Narrated cuts include an MP3. Clips use original effects and music.

## Cost and privacy

Previews use a local guide voice on macOS when available, or captions. The writing agent may use your configured account. Narration uses the Liam voice with the key in **Settings → API keys** and a maximum of 1,600 characters per request. Check the status if a render stops. The desktop will not automatically repeat a billed request. Provider usage can occur before an export fails.

Paired devices receive the MP4 through the private workspace. The phone checks each chunk and the assembled movie before playback. The local editing files stay under `~/.mags-private/devlogs`. Keep that directory private. A later render replaces the current workflow video in Companion. Save a copy on your phone to keep older cuts there.

## Another computer

Install the updated desktop and adapter. With Python 3.10 or newer and a supported Python wheel for your platform, run `python3 tools/devlog/setup.py` in MAGS, or `py -3 tools/devlog/setup.py` on Windows. The release also contains the same setup script. It creates a separate environment for this user under `~/.local/share/mags-private/devlog` with Pillow and a private FFmpeg. Reopen MAGS when workflow activity allows. A missing renderer or voice key affects only the video.
