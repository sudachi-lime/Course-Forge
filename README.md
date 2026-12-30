# course-forge

> **Work in progress. This README is temporary.** Parts of it are not built yet. Don't rely on course-forge for data you can't afford to lose.

course-forge is an open-source, degree-agnostic study coach written in Rust, intended for Linux and Windows. It is a study tool, not a homework solver: you write your own attempt before a session is accepted.

## Principles

- **Attempt first.** The study gate is enforced in code.
- **No homework-solving mode.**
- **No copyrighted courseware in the repository.** Courses are described in user-supplied JSON "degree packs".
- **Your notes stay yours.** Generated Obsidian content stays inside managed markers.

## Current status

| Area | Status |
|---|---|
| Study gate, degree pack validation, history | Working |
| Card drafts | Working |
| Card sync to Anki | Working against a test stand-in, not yet checked with real Anki |
| Ingest local files | Working (simple citation matching) |
| Web UI | Basic: study, history, card drafts |
| Obsidian notebook writer | Library only, no command yet |
| AI feedback | Ollama, tested against a stand-in only |

## Building

You need a recent stable Rust toolchain (1.85 or later) and a C compiler.

```sh
git clone https://github.com/sudachi-lime/Course-Forge.git
cd Course-Forge
cargo test
cargo install --path cli    # installs course-forge
cargo install --path web    # installs course-forge-web
```

So far it has only been tested on Linux.

## Command line

```sh
course-forge paths
course-forge config
course-forge pack validate packs/example-degree-pack.json
course-forge study                 # asks you everything
course-forge study -m quiz -c practice -p "TCP"
course-forge history
course-forge show 1
course-forge card add --course EX-NET101 --front "SSH port?" --back "22"
course-forge card list
course-forge card discard 1
course-forge card sync
course-forge ingest --path notes.md
```

In a terminal, `study` and `card add` ask for anything you leave out. Finish an attempt with a single `.` on its own line. If it is too short, you can keep adding to it.

In a script, pass every option and pipe the attempt in.

`card sync` needs Anki running with the AnkiConnect add-on. Cards go to a deck named after the course code, using the `Basic` note type.

## Web UI

```sh
course-forge-web
```

Then open <http://127.0.0.1:3000>. It only accepts connections from the same computer and has no login.

## AI feedback

Install [Ollama](https://ollama.com), then download the model:

```sh
ollama pull gemma4:12b
```

After an attempt is accepted and saved, the model replies with hints and questions. It is told not to give the answer, and to be stricter with graded work, but models don't always follow instructions. If Ollama isn't running, your attempt is still saved. Set `ollama.enabled` to `false` to turn feedback off.

## Settings

Settings are in `config.json`. Edit it any time after installing, then restart the web UI. It is created with the defaults the first time you run `course-forge config` or `course-forge-web`.

| System | Location |
|---|---|
| Linux | `~/.config/course-forge/config.json` |
| Windows | `%APPDATA%\course-forge\config\config.json` |

```json
{
  "web": {
    "port": 3000
  },
  "anki": {
    "url": "http://127.0.0.1:8765"
  },
  "ollama": {
    "enabled": true,
    "url": "http://127.0.0.1:11434",
    "model": "gemma4:12b"
  }
}
```

Set `COURSE_FORGE_HOME` to keep config and data in a folder of your choice.

### Study modes and contexts

| Mode | Minimum words | Practice | Graded assignment | Live assessment |
|---|---|---|---|---|
| `quiz` | 5 | Yes | No | No |
| `concept_check` | 10 | Yes | Yes | No |
| `note_organize` | 20 | Yes | No | No |
| `draft_critique` | 50 | Yes | Yes | No |

An attempt must also add enough words that are not in the prompt. The context is self-declared, and the checks only stop empty, trivial or pasted-back attempts.

## Layout

```
cli/          command-line interface
web/          local web UI
crates/core/  shared logic: rules, storage, notes, Anki
packs/        example degree pack (fictional)
```

## Roadmap

### Study loop
- [ ] Quiz that asks you questions
- [ ] Load degree packs and tie sessions and cards to courses and topics

### Notes and material
- [ ] Command to write Obsidian notes and maps of content
- [ ] Ingest allowlist and better citation extraction

### Interfaces and release
- [ ] Sync to Anki from the web UI
- [ ] Continuous integration on Linux and Windows
- [ ] Desktop app with Tauri v2
- [ ] Packaged releases

## License

GNU Lesser General Public License v3. See [LICENSE](LICENSE).
