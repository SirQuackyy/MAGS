# Local models

Settings → **Local models** routes chosen kinds of agent work to a model server running on
your own computer — [Ollama](https://ollama.com), [LM Studio](https://lmstudio.ai), or any
OpenAI-compatible server — while gameplay code stays on the cloud model. Local tokens are
counted separately (Settings → Local models, Doctor) and never count toward the budget caps.

## Setup

1. Install a server and download a model:
   * **Ollama** (0.13.4 or newer — Codex needs its Responses API): `ollama pull gpt-oss:20b`.
     Ollama listens on `127.0.0.1:11434` by default. Keep it that way: do **not** set
     `OLLAMA_HOST=0.0.0.0` or forward the port — anyone who can reach the server can use it.
   * **LM Studio**: download a model, then Developer tab → *Start server* (or
     `lms server start`); default `127.0.0.1:1234`.
   * **Other servers**: anything that serves `/v1/models` and the OpenAI **Responses API**
     (`/v1/responses`).
2. Settings → Local models → *Use a local model server*, pick the kind, **Test connection**.
3. Click **Check tool calling** next to a model. Agents work by calling tools (read files,
   run Unity commands); small models often can't, and the check tells you before an agent
   gets stuck. Pick a default local model.
4. Under **What runs locally**, switch routes to *Local* — good fits: the ideation chat (docs,
   devlog drafts, translations, conventions) and QA (test/lint fixes). Routes that write
   gameplay code (Unity Systems, Quick Edit, 3D, animation) are marked: a cloud model is
   safer there. **Save settings**; new agent threads use the new routing.
5. Run **Doctor**: the *Local model server* check confirms the server, the Ollama version,
   the default model and its tool-calling check.

A project can pin routes in `.gamedev-agent/project.toml` too:

```toml
[models]
qa-telemetry = { provider = "local", model = "qwen2.5-coder:7b" }
ideation-chat = { provider = "cloud" }   # never local for this project
```

`provider = "local"` only takes effect on machines that turned the local server on; a
model name chosen for a local route is never sent to the cloud (and vice versa).

## How it works

Codex (0.177) supports custom model providers per thread. For a local route the studio
starts the agent's thread with `modelProvider = "studio-local"` and per-thread config
overrides `model_providers.studio-local = { base_url = "<your server>/v1", wire_api =
"responses" }` — your `~/.codex/config.toml` is not touched. (`ollama` / `lmstudio` are
Codex's built-in ids fixed to localhost; a custom id is the supported way to use any URL.)

## Security

* The studio is only a **client** of your server; it never opens a port.
* Only loopback hosts (`localhost`, `127.0.0.0/8`, `::1`) are accepted by default.
  *Allow a model server on another machine* is an advanced switch with a warning: every
  prompt, and the code and project files the agents read, go to that host. Use it only for a
  machine on a private network you control, preferably over https.
* No API keys are sent to local servers.
