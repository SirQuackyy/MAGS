# Make a devlog in MAGS 47

Open **Workflows**, pick a workflow, then choose **Film devlog…** on desktop or expand **Devlog video** on Companion. Add whole workflows or select individual tasks. The open workflow stays included. Selecting an individual task narrows that workflow to the checked tasks. Choose **All tasks** to reset it. The limit is 32 workflows and 256 tasks per cut.

On a desktop you can combine its work with synced cloud workflows. On the phone choose **Cloud** to combine synced work from different computers and the cloud. The desktop option on the phone can use work available on the chosen computer and shared cloud workflows. The same task ID can appear in different workflows.

| Length | Runtime | Maximum ElevenLabs text |
| --- | --- | --- |
| Short | 45 seconds | 1,600 characters |
| Medium | 3 minutes | 4,000 characters |
| Long | 8 minutes | 9,500 characters |
| In depth | 15 minutes | 18,000 characters |

The director divides the running time among chapters. A dense short cut highlights a sample across the selection. The full list stays in the desktop storyboard. For a long cut use several tasks with substantial results. Sparse sources produce more suggested checks and examples. A finished task can still have a failing QA verdict. Read the script before publishing.

## Show the actual game

Leave **Unity footage and game assets** enabled. To show live gameplay, open the matching project or task worktree in Unity, enter Play Mode and demonstrate the change while starting a **desktop** render. Keep the Game view visible. MAGS samples the running game for up to six seconds using the existing AgentBridge. It leaves Play Mode and the open scene under your control. The capture rate depends on the Editor. MAGS only requests frames while the bridge is available.

MAGS also looks for recorded playtests under the selected worktrees and project. Give a recording a descriptive name that matches the task, for example `inventory-slots`. MAGS uses matching screenshots in the recording’s shots folder. A camera preview in Edit Mode is labeled separately. An empty camera, missing bridge or busy Editor can leave a cut without live footage. A view labeled **Current project** shows the open checkout. It cannot establish that another branch has been applied.

Desktop rendering ranks game art against the selected task titles, descriptions and summaries. It can show PNG, JPEG, BMP and TGA art. When the matching Editor is idle it can also render materials, shaders and imported meshes from FBX, OBJ or GLB assets in a temporary Unity preview. Asset matches are based on names and can be imperfect. Check that the footage is relevant and cleared for use. Switch off Unity and game assets to exclude these sources.

A cloud render started on desktop can upload the selected visual sources. A cloud render started directly on the phone uses matching single-part JPEG or PNG art and recorded playtest stills already in the private workspace. It cannot reach into a sleeping computer. To film a live Unity session from Companion, choose that computer for the render.

## Choose an edit

**Mixed**, **Technical diagrams**, **Playful animation** and **Studio art** change the balance of generated visuals. The renderer draws original motion graphics, animated props, diagrams, waveforms, palettes, flipbooks, diagrams of separate parts, and simulated coding or scene editing. These illustrations explain the work. They are separate from Unity captures and project assets. The generator does not record your whole monitor, keyboard or microphone.

The desktop uses a read-only writing session when available. The cloud and offline fallback use the built-in director. The script draws from selected evidence, explains technical mechanisms and distinguishes possible experiments from saved results. Every new video uses **ElevenLabs v4**. Choose **Render with ElevenLabs v4** and confirm the character limit. An ElevenLabs key is required on the selected renderer. The service sends the performance script in batches of up to 1,600 characters, including delivery cues. A failed job can still use credits. MAGS stops if narration fails and never automatically retries a billed request. Older videos remain playable. Update the desktop and its sync adapter before requesting a desktop render from the phone.

**Auto** chooses Liam for a short or medium mixed cut, George for a longer mixed cut or studio art, Alice for diagrams and Laura for playful animation. Select a name to override it. One narrator stays with the whole story. The director adds occasional delivery cues for questions, setbacks, explanations and punchlines. ElevenLabs decides how to perform each cue. Captions follow the returned word timings and omit the cues. Desktop exports include the spoken text in \`script.txt\`, directed text in \`performance.txt\` and voice settings in \`storyboard.json\`.

## Rendering and playback

**This desktop** keeps editable shots, generated art, captions, a chapter list, the script, timeline and final MP4 under `~/.mags-private/devlogs`. Keep MAGS open for a local render. The private workspace receives the finished movie. On another computer run `python3 tools/devlog/setup.py` or `py -3 tools/devlog/setup.py` on Windows with Python 3.10 or newer, then use the updated desktop and adapter.

**Cloud** sends selected evidence and included visual sources to the private workspace. Wait for **Queued** or **Rendering** before disconnecting the submitting device. The cloud host runs one isolated render at a time. The deliverable is a verified MP4. Cloud working files are temporary. A lost worker lease marks the job interrupted and allows another request. A movie job cannot restart, approve or merge development work.

Choose the same workflow and render destination to find the latest cut. Use **Watch** or **Share video** on iPhone and **Show video** on the submitting desktop. Save a copy before making another cut for the same workflow. Downloads are checked in chunks and again against the final digest. The phone needs enough storage for the entire file.
