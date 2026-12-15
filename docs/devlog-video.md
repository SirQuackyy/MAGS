# Film a workflow

Open a workflow on the desktop and choose **Film devlog** to render a private preview of its current task list. **Show video** reveals the MP4, the source clips under `shots`, a script, an edit timeline and captions. Rendering is optional. It does not run a game task or record your screen, keyboard or microphone. Starting a new cut leaves prior exports on the desktop. Start another cut after the workflow changes to include the latest results.

In Companion 44 open **Workflows**, select a desktop workflow and expand **Devlog video**. Choose **Film devlog preview** or **Render with ElevenLabs**. The named computer must be online with the updated adapter and renderer. After sync, choose **Watch**. The previously published video is available while the desktop is offline. Use **Share video** to save or share it yourself.

## Narration and privacy

The desktop prepares a script with its read-only writing agent using the selected workflow title, task names and states. It has a local fallback when the writing session is unavailable. Clips are labeled replays. Typing uses illustrative pseudocode and the scene view uses animated stand-ins. The counts come from the saved workflow snapshot. Gameplay footage, live editor input, terminal logs and credentials are not included. Review generated explanations before publishing.

Previews use a local guide voice on macOS when available, or captions. **Narrate** asks for confirmation before sending the short script to ElevenLabs with the key in **Settings → API keys**. It uses Liam and a maximum of 1,600 characters per request. If the app closes during a render, check the status before requesting a new one. The desktop does not automatically replay a billed request. Provider usage can occur before a failed export.

Paired devices receive the rendered movie through the private workspace. The upload uses verified objects of up to 4 MiB. The phone checks every chunk and the assembled movie before playback. Local shot files, source scripts and API responses stay under `~/.mags-private/devlogs`. Keep that directory private.

## Setup for another desktop

With Python 3.10 or newer and a supported Python wheel for the platform, run `python3 tools/devlog/setup.py` from MAGS. On Windows use `py -3 tools/devlog/setup.py`. This creates a per-user environment under `~/.local/share/mags-private/devlog` with Pillow and a private FFmpeg. Install the matching desktop and adapter, reopen the desktop when workflow activity allows, and verify the connection in Companion. A missing renderer or voice key affects the film only.
