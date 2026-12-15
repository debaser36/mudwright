# Open questions

Parking lot for questions that are not decided yet. When a question is answered, record the answer in the relevant doc or ADR and delete the entry here; git keeps the history.

Next free number: 028

## Q-003: Does the full game publish a modding build with the editor?

- Context: GAME-VIS settles modding for the demo: mods reach every content kind and asset, the demo ships no editor, and formats carry no stability promise before the full game's release. Still open: whether the full game publishes a modding build, a development build with the editor and hot reload, running from content sources. That ships raw assets, so it depends on the game's assets being its own or licensed for redistribution as sources (GAME-VIS, Project size). Release builds exclude the editor (ENG-GOAL-017), so a modding build is a separate download.
- Blocks: full-game modding plans; ENG-GOAL-017 is revisited only if the answer is to put the editor into release builds.

## Q-013: Where does the demo end, and which placeholder assets may remain at its release?

- Context: GAME-VIS fixes the demo's definition of done and sets its target playtime for a first playthrough at 2 to 4 hours. Still open: the story end point, and which placeholder pack assets may remain at release, within GAME-VIS's asset-license rule. Both need Phase 2 game design first.
- Blocks: Phase 3 milestones; public release of the demo.

## Q-021: Does the full game voice English?

- Context: GAME-VIS has the full game voice every dialogue line and bark in German, with English as a text translation. Voicing English too is decided once German voice-over shows what it costs in money and time.
- Blocks: full-game voice-over production plans.

## Q-024: Does the 6 GB RAM budget leave enough room on Windows?

- Context: ENG-GOAL budgets the process at 6 GB peak RAM on an 8 GB reference machine, and a budget run that uses swap fails. A Windows 11 desktop alone often uses 3 to 4 GB, so a 6 GB process may push Windows into the page file. Once the benchmark scene runs, measure the reference machine's idle desktop use under Windows and Linux, then either keep 6 GB with the page-file rule on Windows, lower the budget, or allow paging on Windows.
- Blocks: ENG-GOAL's RAM budget and its page-file rule on Windows; ENG-GOAL-004.

## Q-025: May the Windows cross-build use cargo-xwin, which accepts Microsoft's license for the MSVC runtime and Windows SDK?

- Context: ENG-PLAT cross-compiles the Windows build from the Linux dev shell, for example with cargo-xwin, which downloads Microsoft's C runtime and Windows SDK and requires accepting their license. Accepting a license in Nico's name is his decision (CLAUDE.md, Implementation authority). Without it, Windows builds come only from the CI runner. The aarch64 dev server can't run the result either way, since Wine there runs only ARM Windows programs.
- Blocks: ENG-PLAT-003.

## Q-026: May CI run fuzz jobs on GitHub Actions?

- Context: ENG-DATA-021's Accept asks for a nightly CI fuzz run of 1 hour against the TOML path, the dialogue parser, and the condition and effect parser, and ENG-MOD-024's for a fuzz job that runs each of its targets for at least 10 minutes per release: the archive reader, the message parser, and the cook of each of the 8 engine asset kinds. Both are in place as tests: `malformed_input_never_panics` in the content crate and the `fuzz` test binary of the `mudwright` crate, one test per target. A short pass of each runs in every gate, and `just fuzz [seconds] [seed]` runs them for longer. A nightly job of an hour each for the parsers uses about 1,800 runner minutes a month or more, and the release job about 100 minutes per release, which can exceed a plan's free minutes and cost money, so scheduling them is Nico's decision (CLAUDE.md, Implementation authority). Without them, longer runs happen only by hand.
- Blocks: ENG-DATA-021, ENG-MOD-024.

## Q-027: May the engine keep symphonia, whose license is MPL-2.0?

- Context: The sound cooker decodes WAV, FLAC, and Ogg Vorbis, and streamed sounds decode Vorbis, with symphonia 0.6.1, which ENG-AUD (Sound asset kind) names. Its license is MPL-2.0, a per-file copyleft: used unmodified, a release must tell its users where symphonia's source is, and changes to symphonia's own files would have to be published under MPL-2.0. The Rust rules let Claude add only MIT, Apache-2.0, BSD, ISC, Zlib, or Unicode crates without asking, and accepting a license in Nico's name is his decision (CLAUDE.md, Implementation authority). The M16 conformance review raised it. The permissive decoders, lewton for Vorbis (MIT or Apache-2.0, last release January 2021) and claxon for FLAC (Apache-2.0, August 2020), fail the rules' two-year release test, so replacing symphonia means taking them anyway or writing the decoders. Recommendation: keep symphonia, and name it with a link to its source in the game's license notices.
- Blocks: public release of the demo.
