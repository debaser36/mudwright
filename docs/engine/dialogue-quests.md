---
id: ENG-DLG
title: Dialogue and quests
status: review
summary: The dialogue and quest content kinds and their runtime: topics and the dialogue syntax, line tags, how conversations start, run, and end, how they engage and detain NPCs, barks, quest state, and the journal.
depends: [ENG-GOAL, ENG-ARCH, ENG-CORE, ENG-LOOP, ENG-DATA, ENG-ENT, ENG-SIM, ENG-SAVE, ADR-0003, ADR-0008, ADR-0013, ADR-0015, ADR-0031]
---

# Dialogue and quests

## Purpose

Conversations and quests are how content reacts to the player's choices. This spec defines the two content kinds that hold them, the dialogue syntax ADR-0008 requires, and the running state of each.

## Scope

- In: the dialogue syntax and its file extension, the `dialogue` and `quest` content kinds, line tags, how a conversation starts, runs, and ends, when an NPC is engaged and detained against its routine, barks, quest state and what ending it means, the journal, how this running state behaves in saves and hot reload, the game settings it reads, and the query functions and effects it registers.
- Out: the dialogue screen's layout and focus, and how a disabled choice looks (UI spec); playing voice clips (audio spec); translation keys across content roots, fallback, and exchange format (localization spec); whether a game refuses saves during a conversation (each game).

## Design

### Topics

An NPC's dialogue is the set of **topics** offered for it, gathered from every `dialogue` entry (ADR-0015). A topic names the character entry it belongs to, so every entity from that entry offers it, and it has a condition. When a conversation is at its **topic menu**, the player's choices are the topics for that NPC whose conditions hold, followed by the leave choice. Inside a topic, lines, choices, and jumps branch as in a tree. When the topic ends, the conversation returns to the menu.

So a quest's lines for the smith can sit with the quest, and a mod adds a topic to the smith without replacing an entry.

Topics are sub-entries of their dialogue entry (ENG-DATA, Content kinds), and so are the **nodes** that jumps target, so running state finds its place again by ID after an edit.

The topic menu orders topics by their `order` value, 0 unless set, then by entry ID and topic ID, so it is the same on every run.

### Told topics

The engine records which topics have been **told**. A topic is offered only until it is told, unless it is marked **repeatable**. So story topics disappear once heard with no effort from the author, and a trade topic is marked repeatable.

A topic counts as told when it queues its first effect or reaches its end, whichever comes first. A conversation cut off before anything happened therefore offers the topic again, and one cut off after a reward doesn't offer the reward twice.

Told is shared by default: a topic offered for a template entry, once told by one guard, is told for all of them, which suits news the player now knows. A topic marked **per entity** is told per NPC instead, for small talk that each guard should offer once. `told(t)` reads a shared topic, and `told_by(t, npc)` a per-entity one; using the wrong one is invalid content.

The told set is a world-state resource. It grows by one per shared topic told. Per-entity marks are a persistent component on the NPC, so they grow only with marked topics and the NPCs that told them.

### Dialogue syntax

Dialogue entries are written in the dialogue syntax (ADR-0008), which reads like a screenplay. Blocks nest by indentation:

```text
dialogue missing_smith_talk
var asked_twice = false

topic ask_work for smith
  when not quest_started(missing_smith)
  menu "Any work for me?"                       #line:p2x8rm

  speaker: My apprentice went to the old mine.   #line:k3f9qa
  speaker: Three days, and not a word.           #line:m0d4ze
  choice "I'll find him."                        #line:a81bz0
    do set_step(missing_smith#ask_around)
    speaker: Bless you.                          #line:q7v2lc
  choice "Not my problem."                       #line:h5w1tn
    speaker: Figures.                            #line:c9e3ub
    -> grumble
  speaker: Watch out for the foreman.            #line:t2n8wd

topic bring_ring for smith
  with smithy#wife as wife
  when quest_at(missing_smith#found_ring)
  menu "I found this ring."                     #line:z6b1kq

  speaker: That's his. Where is he?              #line:e5u7mh
  wife: Tell me he's alive.                      #line:w3c9fj

node grumble
  speaker: Nobody helps anybody anymore.         #line:x4r6pd
  -> end
```

| Element | Meaning |
| --- | --- |
| `dialogue <id>` | Starts an entry; the lines below it belong to it. `dialogue <id> replace` is the replace marker (ENG-DATA, Files and entries). The syntax has no patch marker (ADR-0031): a mod changes an existing dialogue entry only by replacing it, and adds topics through entries of its own (see Topics). |
| `var <name> = <default>` | Declares one of the entry's variables, as `vars` does in TOML (ENG-DATA, World-state variables). Only directly after the `dialogue` line. |
| `topic <id> for <character>` | A topic offered for that character entry. |
| Topic header | Lines directly under `topic`: `when <condition>`, `menu "<text>"` (required), and the optional `opening`, `repeatable`, `per_entity`, `order <n>` (default 0), and `with <speakers>`. |
| `node <id>` | A jump target within the entry. |
| `<label>: <text>` | A line. The label is `speaker`, `player`, or an extra speaker's label. |
| `choice "<text>"` | A player choice, with its own indented body. Lines directly under it, before its body, may give `when <condition>`, which hides it while the condition doesn't hold, and `shown`, which shows it disabled instead. |
| `if <condition>`, `else` | A branch without a choice. |
| `do <effect>` | Queues an effect (ENG-DATA, Effects in content). |
| `-> <node>`, `-> end` | Jumps to a node, or ends the conversation. |

**Flow** runs from element to element:

- Consecutive `choice` lines at one indentation form a **choice group**, shown as one menu. After a choice's body ends without a jump, flow continues after the group, so branches rejoin without a node. A group with no choice that can be picked is skipped.
- Reaching the end of a topic, or of a node, ends the topic, and the conversation returns to the topic menu.
- A jump reaches a node of the same entry and doesn't return.

**Extra speakers** in `with` are a unique entry, whose label is its entry ID, or a placed entity `<place entry>#<name>`, whose label is `<name>`. `as <label>` sets another label. Two speakers with one label in a topic, a label `speaker` or `player`, an extra speaker that isn't a character, and an extra speaker that is the topic's own character are invalid content. Extra speakers must stand near the conversation owner to be present (see Participants), so they are people the owner lives or works with.

Conditions and effects go through the same parser as in TOML (ENG-DATA, Condition language), so an error inside one points at its position in the dialogue file.

Indentation is significant, so a choice's reply stays next to it and short branches need no labels. A file indents with one character, tabs or spaces, fixed by its first indented line; a line indented with the other is a syntax error, reported with its line and column. Blocks nest at most 32 levels deep below a topic's or node's body, so no file exhausts the parser's stack.

The file extension is `.dlg`, and a file can hold several `dialogue` entries. A comment is a line whose first non-blank characters are `//`; there are no comments at the end of a line, so line text runs to the end of the line, less its tag, and may contain `//`. In the quoted text of `choice` and `menu`, `\"` stands for a quote and `\\` for a backslash. Line text is a message that may read message globals but no passed values (ADR-0030). A choice's text appears only in the menu; a topic that wants the player character to say it writes a `player:` line.

### The dialogue kind

The `dialogue` kind registers, beyond the syntax above (ENG-DATA, Content kinds):

- Sub-entries: topics and nodes, which share one ID space within the entry.
- Its check function: every `for` names a character entry; every jump names a node of the entry; every label is defined; `told` names a shared topic and `told_by` a per-entity one. The `say` effect type's parameter check, which runs wherever a `say` appears, in any kind, checks that its node is a valid bark (see Barks).
- Its reload function: a running conversation resolves its position (see Saves and hot reload), and told marks for removed topics are dropped with a warning.

Dialogue entries load at Boot, like items and quests, so a conversation never waits for its content.

### Line tags and voice

Every **taggable element**, a line, a `choice`, or a `menu`, has a **line tag**, its stable ID, which ADR-0008 requires. Authors write them without tags, and the **tagging command** of the game binary appends a tag to each untagged one in the dialogue sources. A tag never changes after that, so an element keeps its translations and voice clips through edits to its text, reordering, and moves to another entry or file.

The command appends one space and the tag, `#line:` and six random lower-case letters and digits, before the line's end, and changes nothing else. It draws again for any tag already used in the content root or earlier in the same run, so it never makes a duplicate. So it needs no lossless tree of the dialogue syntax (ADR-0008, Consequences). A development build accepts untagged elements and warns about each one. Cook mode and the mod cook reject them as invalid content, because an untagged element can't be translated or voiced, so a mod with one is disabled (ENG-DATA, Validation and invalid content).

Translations and voice clips are found by tag and language, so no line names its clip. Taggable elements are therefore the exception to ENG-DATA's assumption that a text's key derives from its kind, entry, sub-entry, and field: their key is the tag. Text in TOML kinds, such as journal text, keeps the derived key. Per-language extra data, such as a phoneme track for lip sync, can be found the same way (ENG-ARCH, Kept-possible checklist).

A tag is unique within its content root; a duplicate, for example from a copied line, is invalid content naming both.

ENG-LOC defines how keys from different content roots stay apart (Text keys) and a clip's logical path (Voice clips and language packages). The tagging command writes each changed file atomically, and hot reload picks the change up like any other edit.

### Game settings

A game sets these at registration, as it sets the clock rate (ENG-SIM, In-game clock):

| Setting | Meaning | Default |
| --- | --- | --- |
| Detention | Whether conversations detain their participants (see Detaining NPCs). | Off |
| Conversation distance | How near the player a participant must be (see Participants). | 5 m |
| Line advance | Whether a line waits for the player after its clip or reading time, or advances on its own. | Wait |
| Reading time | How long a line without a clip lasts when it advances on its own: a base time plus a time per character. | 1 s + 0.05 s per character |
| Leave text | The text key of the leave choice. | None; required |

### Starting a conversation

A conversation starts through the `start_conversation(npc)` effect, or the same call from game code. The game binds it to its own interact action, and an NPC that walks up to the player is game AI that ends with this effect. The engine doesn't start conversations on its own.

It starts only if no conversation runs and the NPC is live, not inert (ENG-SIM, Inert NPCs), and within the conversation distance of the player. Otherwise it does nothing and logs a debug entry; for an absent NPC it logs a warning, as for every effect (ENG-ENT, Entities that aren't loaded).

A topic can be marked **opening**. When a conversation starts, the first opening topic in menu order that would be offered, so whose condition holds and that isn't told, runs at once, before the topic menu appears. So an NPC can address the player first, such as a guard stopping them at a gate. The player can't leave during it, since the leave choice belongs to the topic menu.

In a topic's conditions and effects, the bound name `speaker` holds the conversation's NPC as an entity value (ADR-0013), so one topic serves every entity from a template character entry.

The leave choice ends the conversation. It shows the game's leave text and has no tag of its own.

### Participants

A conversation belongs to one NPC, its **conversation owner**, whose topics form the menu. A topic's **extra speakers** speak lines but add no topics. A topic is offered only while its extra speakers are present: live, not inert, and within the conversation distance of the player.

Every participant is engaged (ENG-SIM, Selection for full simulation) while it takes part. The owner takes part from the start, and an extra speaker from the start of the first topic that names it until the conversation ends.

Distances are 3D, measured between the player's entity and each participant's `Transform`.

### Detaining NPCs

With the detention setting on, conversations **detain** their participants. While an NPC is detained, its routine doesn't move it. Detention is transient and lasts exactly as long as the NPC takes part, so no content has to end it.

Detention is separate from routine suspension (ENG-SIM, Routine suspension). Ending detention doesn't release a suspension, so a companion stays suspended after a conversation with them. A detained NPC whose routine isn't suspended walks to its current period's position when detention ends, as on release from suspension.

Detention is a transient component.

### Running a conversation

A conversation is a world-state resource. Screens drive it through UI commands: pick a choice, advance a line, skip a line (ENG-ARCH, Logic in content). The **runtime** steps it at one point: in states that run ticks, in the pre-tick phase right after UI commands are applied; in other states, at the end of the UI update. So it runs whether or not the game's dialogue screen pauses ticks (ENG-LOOP, State model).

Each step, the runtime runs elements until it reaches a **wait point**:

- A line being shown.
- A choice group or the topic menu, waiting for a pick.
- A `do`: the runtime queues the effects of consecutive `do` elements and stops. In states that run ticks, they are applied at the end of the pre-tick phase; in other states, at the end of the UI update in which the runtime stepped, like the effects of UI commands applied there (ENG-ARCH, Logic in content). Effects that those effects queue are deferred as usual, and in states without ticks wait for them. The runtime continues after the run in its next step.

So every condition, whether a menu's, a choice's, or an `if`, is evaluated when the runtime reaches it, after every effect before it has been applied: `do asked = true` followed by `if asked` takes the branch. A run of `do` costs one step of latency: one tick, or one frame where no ticks run.

**Pacing**: a line with a voice clip for the current language lasts at least as long as the clip (ENG-GOAL-016). A line without one lasts its reading time when it advances on its own: a base time plus a time per Unicode scalar value of the line's formatted text in the current language. After that, the line advance setting decides whether it waits for the player. A line's time, whether its clip's cooked length or its reading time, is real time, measured by the platform's monotonic clock, so the clock rate doesn't change it. It counts in frames that run ticks, and in other frames outside Hold while the dialogue screen holds input focus (ENG-UI, Screen stack), so a pausing dialogue screen doesn't stop its own lines, and an overlay over it, such as a notification, doesn't either. A modal screen opened over it, such as a pause menu, and Hold freeze the line, and the runtime pauses and resumes the line's clip with it, so the two stay in sync (ENG-AUD, Application states). The skip command ends the current line at once, stopping its clip, and the runtime continues. A conversation that ends while a line's clip plays stops the clip too.

### Ending a conversation

A conversation ends:

- When the player picks the leave choice, the runtime reaches `-> end`, or the `end_conversation` effect or game code ends it.
- When a participant stops being live or becomes inert.
- When a participant is more than the conversation distance plus 1 m from the player, so an NPC standing at the edge doesn't end it repeatedly.
- When the world is unloaded, or a reload removes its position (see Saves and hot reload).

Ending doesn't undo or drop effects already queued: they are applied as usual. Elements not yet reached never run, so a topic cut off before its second `do` never queues it. At the end, the conversation removes its engagement reason (ADR-0025) and detention from every participant.

Combat, damage, and similar events end a conversation only through game code or effects, because the engine has no combat rules of its own.

### Barks

A **bark** is a line an NPC speaks outside a conversation, such as calling out to the player in passing. The `say(npc, dialogue#node)` effect plays a node's lines as a bark, with their subtitles and voice clips in the world, and no menu, engagement, or detention. Barks reuse line tags, so they are translated and voiced like other lines.

A node that a `say` names has only `speaker` lines and `if` blocks: no choices, jumps, other labels, or `do`. In a bark, the bound name `speaker` holds the barking NPC, so its `if` conditions can name it.

A bark always advances on its own: each line lasts its clip, or its reading time if it has none, whatever the line advance setting is, because no one is there to advance it.

An NPC plays one bark at a time. A `say` for an NPC that is barking, in a conversation, not live, or inert does nothing and logs a debug entry; for an absent NPC it logs a warning. Starting a conversation with a barking NPC cuts the bark off.

Barks are transient: a save drops them, and they never count as told. Two NPCs chatting is game code or AI that alternates `say` calls. Whether a bark's subtitle shows, and at what distance, is the UI spec's.

### The quest kind

A quest is written in TOML:

```toml
[[quest]]
id = "missing_smith"
title = "The missing apprentice"
vars = { tries = 0 }

[[quest.steps]]
id = "ask_around"
journal = "The smith's apprentice went to the old mine and hasn't come back."
next = [{ when = "has_item(apprentice_ring)", to = "found_ring" }]

[[quest.steps]]
id = "found_ring"
journal = "I found the apprentice's ring in the mine."
next = [{ when = "told(missing_smith_talk#bring_ring)", to = "found" }]

[[quest.steps]]
id = "found"
end = true
effects = ['give_item(smiths_hammer)']
journal = "The apprentice is alive. The smith gave me his old hammer."
```

| Field | Type | Required | Meaning |
| --- | --- | --- | --- |
| `title` | Text | Yes | The quest's name in the journal. |
| `repeatable` | Boolean | No, default false | See Repeatable quests. |
| `steps` | List of steps, sub-entries | Yes, at least one end step | The quest's steps. |
| `steps.id` | Sub-entry ID | Yes | The step's ID. |
| `steps.end` | Boolean | No, default false | Entering this step finishes the quest. |
| `steps.journal` | Text | No | The text of this step's journal entry. |
| `steps.effects` | Effect list | No | Queued when the quest enters the step. |
| `steps.next` | List of step transitions | No | Each a `when` condition and a `to` step of this quest. |

The kind's check function rejects a quest with no end step, an end step with step transitions, and a `to` that names no step of the quest. References to a step from other content, as in `set_step` or `quest_at`, are checked like any reference to a sub-entry (ENG-DATA, Validation and invalid content). Its reload function resolves quest states and journal entries by step ID (see Saves and hot reload).

Quests load at Boot (ENG-DATA, Cooked form). There is no start step: a quest starts at whichever step content sets first.

### Quest state

A quest is a state machine with one **current step**: it is not started, at exactly one step, or finished. `quest_at(missing_smith#ask_around)` (ENG-DATA, Condition language) asks for the current step. A branch is a step that leads to different steps. Parallel goals use the quest's variables or a second quest.

So a quest's state is one value that hot reload resolves by ID and a save stores as such. The cost is that goals done in any order, such as collecting three things, are counted in variables, not in steps.

Entering an **end step** finishes the quest, and a finished quest remembers that step, so `quest_at` tells outcomes apart, such as `missing_smith#found` and `missing_smith#gave_up`, with no separate outcome value.

Quest states are a world-state resource. A quest's variables are not part of its state: they keep their values whatever happens to the step.

### Advancing quests

A quest changes step in two ways:

- **By effect**: `set_step` sets a quest's step from any content, such as a dialogue topic in which the smith sends the player on. Setting a step of a quest that isn't started starts it.
- **By step transition**: the engine checks the step transitions of every started quest's current step once per tick, so picking up the ring can advance a quest with no effect on the item.

Entering a step queues its effects, by either way. Quest logic can therefore sit in the quest, with dialogue only setting steps where a conversation decides them. The cost is the per-tick check, which grows with the started quests' step transitions and runs within the content logic budget (ENG-ARCH, Frame budget).

A step's transitions are tried in list order, and the first whose condition holds is taken. A quest takes at most one step transition per tick, and none in a tick in which an effect already set its step. The quest records the tick in which an effect last set its step, where effects applied from the start of a tick's pre-tick phase to the end of its post-tick phase belong to that tick, and the check skips a quest whose recorded tick is the current one. Setting a quest to the step it is already at does nothing and logs a debug entry, so it queues no effects and adds no journal entry. So a chain of steps whose conditions all hold advances one step per tick and can't loop within one, as with effect cascades (ENG-ARCH, Logic in content).

The check is one system in the tick phase.

### Journal

When a quest enters a step with journal text, the engine adds a **journal entry** that records the quest, the step, and the in-game time, not the text. The text is read from the current content when shown, so it follows the current language and hot reload. Entering the same step again, after leaving it, adds another entry. The **journal query** returns the entries in the order they were added, each with its quest, step, and in-game time, for the journal screen that ENG-UI defines.

The journal is a world-state resource. It grows by one entry per step with journal text that a quest enters.

### Repeatable quests

A finished quest stays finished: setting a step of it does nothing and logs a debug entry. A quest marked repeatable starts again instead, and its journal entries are removed. Its variables keep their values, so a bounty board can count bounties done.

The rule protects one-off story quests from a stray effect that would rerun them and their rewards.

### Saves and hot reload

The conversation, the told set, quest states, and the journal are world-state resources, registered under stable names (ENG-CORE, Global state: resources), so saves and edit-mode snapshots hold them (ENG-SAVE, World state in memory). Whether a game lets the player save during a conversation stays each game's rule.

Saves are serialized at the save point (ENG-LOOP, Save point), after the tick, and so after the runtime's step and the effects it queued. A saved conversation is therefore always at a wait point. Its position is saved as:

- The topic or node, by ID, or that the conversation is at the topic menu, which needs nothing more. An opening topic is saved like any other topic.
- The path of the current element within it, with a fingerprint of the topic or node's cooked form.
- The tag of the current line, or of the first choice of the current group, where the wait point has one.

On load, or after a reload, the position resolves in this order:

1. If the fingerprint matches, the path is used: the conversation resumes at the start of the line, at the menu, or after the effects, exactly where it was. Effects already applied, and those in the saved deferred-effect queue (ENG-SAVE), are not run again.
2. Otherwise, if the tag is found in the same topic or node, it resumes there.
3. Otherwise, if the topic or node still exists, the conversation returns to the topic menu, with a warning. No element runs twice.
4. Otherwise, it ends, with a warning, by ENG-DATA's rule for running state.

Loading adds the conversation's engagement reason, and detention if the setting is on, again to the participants of a restored conversation, since both are transient (ENG-SIM, Selection for full simulation).

When a quest's current step no longer exists, on load or reload:

- A started quest returns to not started, with a warning. This is what ending a quest's running state means (ENG-DATA, Hot reload).
- A finished quest stays finished, with no known outcome: `quest_at` is false for every step. So a patch or mod update that removes an end step can't make a one-off quest run again.

Told marks and journal entries for topics and steps that no longer exist are dropped, with a warning each. So are marks of the wrong kind, left when a topic changes between shared and per-entity. Per-entity marks on a stored NPC are ignored on read once their topic is gone or changed kind, and dropped, with one warning per topic, when the NPC's marks are next written or loaded, so no stored block is scanned.

### Queries and effects

This spec registers these query functions and effect types (ADR-0003), so mod scripting could reach everything it defines (ENG-ARCH, Kept-possible checklist). As everywhere, they answer the same for a live and a stored entity, and do nothing for an absent one (ENG-ENT, Entities that aren't loaded).

Query functions:

| Function | Returns | For an absent entity | Meaning |
| --- | --- | --- | --- |
| `told(t)` | Boolean | Not applicable | Shared topic `t` has been told. |
| `told_by(t, npc)` | Boolean | False | Per-entity topic `t` has been told by `npc`. |
| `quest_at(s)` | Boolean | Not applicable | The quest's current step is `s`, including its end step once finished. |
| `quest_started(q)` | Boolean | Not applicable | Quest `q` is at a step and not finished. |
| `quest_finished(q)` | Boolean | Not applicable | Quest `q` is finished. |
| `in_conversation(e)` | Boolean | False | `e` takes part in the running conversation. |

Effect types:

| Effect type | Meaning |
| --- | --- |
| `start_conversation(npc)` | Starts a conversation owned by `npc` (see Starting a conversation). |
| `end_conversation()` | Ends the running conversation, if any. |
| `set_step(s)` | Sets a quest's step, starting it if needed (see Advancing quests). |
| `say(npc, n)` | Plays node `n` as a bark by `npc` (see Barks). |

Game code reaches the same operations, and the journal query, through the world layer's API.

## Requirements

- **ENG-DLG-001** (MUST): Dialogue entries written in the dialogue syntax cook and load as entries of the `dialogue` kind, like entries from TOML.
  - Accept: A test `.dlg` file with two dialogue entries cooks and loads, and both entries and their topics and nodes can be read by ID.
  - Refs: ADR-0008
- **ENG-DLG-002** (MUST): The topic menu lists exactly the topics offered for the owner's character entry whose conditions hold and that are not told or are repeatable, in `order`, entry ID, and topic ID order, followed by the leave choice.
  - Accept: A test NPC has five topics: in entry `a`, `a_new` with no `order` and `a_five` with `order 5`; in entry `b`, `b_rep`, told and repeatable with no `order`, `b_false` with a false condition, and `b_told`, told. The menu shows `a_new`, `b_rep`, `a_five`, then the leave choice, identically on 10 runs.
  - Refs: ADR-0015
- **ENG-DLG-003** (MUST): A dialogue entry adds a topic to an existing character without replacing any entry.
  - Accept: A test mod with a new dialogue entry holding a topic for a game character, with no replace marker, loads without a conflict, and the topic appears in that character's menu.
  - Refs: ADR-0015
- **ENG-DLG-004** (MUST): Reaching the end of a topic or node returns the conversation to the topic menu.
  - Accept: Finishing a test topic whose last element is a line, and a test node reached by a jump, each shows the topic menu again, with the topic gone if it isn't repeatable.
- **ENG-DLG-005** (MUST): When a conversation starts, the first opening topic in menu order that would be offered runs before the topic menu.
  - Accept: A test NPC with three opening topics, the first with a false condition and the second told, starts with the third topic's first line; with all three not offered, it starts at the topic menu.
- **ENG-DLG-006** (MUST): A topic counts as told when it queues its first effect.
  - Accept: Ending a test conversation by game code right after a topic's reward effect is queued leaves `told` true for it and the reward given once, and the topic is not offered in the next conversation.
- **ENG-DLG-007** (MUST): A choice whose condition doesn't hold is hidden, unless it is marked shown, in which case it is shown as disabled and can't be picked.
  - Accept: A test group of three choices, two with false conditions and one of those marked shown, presents the true choice and the marked one, disabled; a UI command picking the disabled one is ignored.
- **ENG-DLG-008** (MUST): The tagging command appends one space and a tag to each untagged taggable element and changes nothing else in the file.
  - Accept: On a test file with CRLF line ends holding an untagged line, choice, and menu, and two tagged lines, the command adds three distinct tags; removing each added space and tag restores the original bytes. A second run changes no file. With the tag source seeded through a test hook to draw an existing tag first, the command writes a different, unused tag.
- **ENG-DLG-009** (MUST): A development build accepts an untagged taggable element with a warning, and cook mode and the mod cook reject it.
  - Accept: A test file with one untagged line loads in a development build, the line plays, and one warning names its position. Cook mode fails with an error at that position, and a test mod holding the same file is disabled with that error.
- **ENG-DLG-010** (MUST): Two taggable elements with the same tag in one content root are invalid content.
  - Accept: Copying a tagged line into another test file fails the cook with an error naming both positions.
- **ENG-DLG-011** (MUST): A line indented with another character than the file's first indented line is a syntax error with a position, not a panic.
  - Accept: A test file whose first indented line uses spaces, with a later choice body indented by a tab, reports one syntax error at that line and column.
- **ENG-DLG-012** (MUST): `start_conversation` does nothing while a conversation runs, or when the NPC is not live, inert, or farther than the conversation distance from the player.
  - Accept: Running the effect for a second test NPC during a conversation leaves the conversation and its participants unchanged. With none running, running it for a stored NPC, an inert NPC, and an NPC 6 m away with a 5 m distance starts nothing, and each logs one debug entry.
- **ENG-DLG-013** (MUST): Every participant is engaged while it takes part in the conversation, and stops being engaged when the conversation ends.
  - Accept: In a test with the NPC budget full, starting a conversation with an NPC outside full simulation gives it full simulation by the next tick; one tick after the leave choice, its `Engaged` no longer holds the conversation reason.
  - Refs: ENG-SIM
- **ENG-DLG-014** (MUST): A topic whose extra speakers aren't all present is not offered.
  - Accept: A test topic with one extra speaker is offered while the speaker stands 3 m from the player, and not offered after it is moved 20 m away.
- **ENG-DLG-015** (MUST): With the detention setting on, a participant's routine doesn't move it while it takes part in the conversation.
  - Accept: A test NPC whose period changes during a conversation stays in place; after the leave choice, it walks to its new period's position. With the setting off, it starts walking at the period change.
- **ENG-DLG-016** (MUST): Ending detention leaves an NPC's routine suspension in place.
  - Accept: After a conversation with a test NPC whose routine is suspended, the NPC is still suspended and doesn't walk to its period position.
  - Refs: ENG-SIM
- **ENG-DLG-017** (MUST): A conversation runs both when the dialogue screen pauses ticks and when it doesn't.
  - Accept: A test topic with one effect completes in the test game once with a pausing and once with a non-pausing dialogue screen, and the effect is applied both times. With a pausing dialogue screen and the advance setting, a 4 s voiced line plays its clip and advances after 4 s ± one frame; opening a pause menu over it for 10 s freezes line and clip together.
- **ENG-DLG-018** (MUST): A condition the runtime reaches after a `do` sees that effect applied.
  - Accept: A test topic with `do asked = true` followed by `if asked` takes the branch, in Play and in Paused.
- **ENG-DLG-019** (MUST): A line without a voice clip that advances on its own lasts its reading time, in real time.
  - Accept: With a reading time of 1 s plus 0.05 s per character, a 20-character test line advances after 2 s ± one tick, also with the clock rate at 60.
  - Refs: ENG-GOAL-026
- **ENG-DLG-020** (MUST): A conversation ends when a participant is more than the conversation distance plus 1 m from the player.
  - Accept: With a 5 m distance, moving a test owner to 5.9 m keeps the conversation; moving it to 6.1 m ends it within one tick. Moving an extra speaker to 6.1 m ends it too.
- **ENG-DLG-021** (MUST): After a conversation ends, no further element of it runs.
  - Accept: Ending a test conversation by `end_conversation` from game code while it shows the line before a topic's second `do` leaves that effect unapplied.
- **ENG-DLG-022** (MUST): Loading a save taken during a conversation resumes at the wait point where it was saved.
  - Accept: Saving at a test topic's second line, quitting to Main menu, and loading shows that line from its start; the same at a choice group shows the group.
- **ENG-DLG-023** (MUST): Hot reload keeps a conversation at its position while that position resolves, and otherwise returns it to the topic menu or ends it, with a warning.
  - Accept: During a test conversation at a node's second line, editing that line's text shows the new text. Inserting a line before it keeps the conversation at the same line. Removing the line returns it to the topic menu with one warning; removing the node ends it with one warning naming the entry and node, and the game keeps running.
  - Refs: ENG-DATA
- **ENG-DLG-024** (MUST): A quest is not started, at exactly one step, or finished at an end step.
  - Accept: `set_step` on a test quest not started makes `quest_started` true and `quest_at` true for that step only; setting an end step makes `quest_finished` true and `quest_at` true for the end step only.
- **ENG-DLG-025** (MUST): Each tick, every started quest takes the first step transition of its current step whose condition holds, and at most one step transition.
  - Accept: A test quest with three steps whose step transitions all hold advances one step per tick; with two step transitions on one step both holding, it takes the first.
- **ENG-DLG-026** (SHOULD): Checking step transitions takes at most 0.1 ms per tick on the reference machine with 200 started quests of three step transitions each.
  - Accept: A benchmark with 200 test quests, each with three step transitions of the form `kills > 5` on an integer variable of the quest, all false, measures at most 0.1 ms per tick for the check.
- **ENG-DLG-027** (MUST): Entering a step with journal text adds a journal entry with the quest, step, and in-game time, and the journal shows the step's current text.
  - Accept: Entering a test step adds one entry with the clock's time; after editing the step's journal text in a development build, the journal query returns the new text for that entry.
- **ENG-DLG-028** (MUST): Setting a step of a finished quest that isn't repeatable does nothing.
  - Accept: `set_step` on a finished test quest leaves it finished at its end step, queues no step effects, and logs one debug entry.
- **ENG-DLG-029** (MUST): A started quest whose current step no longer exists returns to not started and keeps its variables.
  - Accept: Removing the current step of a started test quest by hot reload makes `quest_started` and `quest_finished` false, logs one warning, and leaves its variables unchanged.
  - Refs: ENG-DATA
- **ENG-DLG-030** (MUST): The told set and per-entity told marks survive a save and load.
  - Accept: After telling a shared topic and a per-entity topic, saving and loading gives the same answers to `told` and `told_by`.
- **ENG-DLG-031** (MUST): Loading a save drops told marks and journal entries that refer to content that no longer exists, with a warning each.
  - Accept: Loading a test save after removing a told topic and a step with a journal entry drops the mark and the entry and logs two warnings. Removing a told topic by hot reload drops its mark with a warning. Changing a told shared topic to per-entity makes it offered again by every NPC, and drops the shared mark with a warning.
  - Refs: ENG-SAVE
- **ENG-DLG-032** (MUST): `say` plays a node's lines as a bark without engaging or detaining the NPC.
  - Accept: `say` on a test NPC plays the node's two lines with their subtitles, and the NPC never has `Engaged` or detention.
- **ENG-DLG-033** (MUST): A `say` whose node has a choice, a jump, a `do`, or a line with a label other than `speaker` is invalid content.
  - Accept: Four test effects, each naming a node with one of these, fail the cook with an error each at the offending element.
- **ENG-DLG-034** (SHOULD): Building the topic menu takes at most 0.1 ms on the reference machine for an NPC offered 200 topics.
  - Accept: A benchmark of an NPC with 200 test topics from 20 entries, each with the condition `not asked` on a boolean variable of its entry, all true, measures at most 0.1 ms per menu.
- **ENG-DLG-035** (MUST): A per-entity topic is told per NPC, and a shared topic for all entities of its character entry.
  - Accept: With two test NPCs from one template entry, telling a shared topic by the first removes it from the second's menu; telling a per-entity topic by the first leaves it in the second's menu.
- **ENG-DLG-036** (MUST): A topic cut off before it queues an effect or reaches its end is not told.
  - Accept: Ending a test conversation by game code at a topic's first line, before its `do`, leaves `told` false, and the topic is offered in the next conversation.
- **ENG-DLG-037** (MUST): After a choice's body ends without a jump, flow continues after its choice group.
  - Accept: In a test group of two choices followed by one line, picking either choice plays its body and then that line.
- **ENG-DLG-038** (MUST): A choice group with no choice that can be picked is skipped.
  - Accept: A test group whose two choices have false conditions, one marked shown, is not presented, and flow continues with the line after it.
- **ENG-DLG-039** (MUST): Two extra speakers with one label in a topic, or a label `speaker` or `player`, are invalid content.
  - Accept: Test topics with `with old_mine#foreman, quarry#foreman` and with `with smith as player` each fail the cook with an error at the `with` line.
- **ENG-DLG-040** (MUST): The leave choice ends the conversation and shows the game's leave text.
  - Accept: The topic menu of a test conversation ends with the leave text, and picking it ends the conversation in the runtime's next step.
- **ENG-DLG-041** (MUST): A conversation ends when a participant stops being live or becomes inert.
  - Accept: Despawning a test extra speaker ends the conversation within one tick; so does marking the owner inert.
- **ENG-DLG-042** (MUST): Loading a save taken during a conversation engages its participants again, and detains them if the detention setting is on.
  - Accept: After loading a test save taken mid-conversation with detention on, every participant has `Engaged` and detention by the first tick.
- **ENG-DLG-043** (MUST): A save taken while the runtime waits after a `do` applies that effect exactly once after loading.
  - Accept: A test topic with `do tries = tries + 1` followed by a line, saved at the save point after the `do`'s tick and loaded, ends with `tries` one higher than before the topic.
- **ENG-DLG-044** (MUST): Effects a conversation queued before it ends are applied.
  - Accept: A test topic with `do give_item(letter)` followed by `-> end` ends the conversation, and the player has the letter one tick later.
- **ENG-DLG-045** (MUST): A line with a voice clip for the current language lasts until its clip ends, unless skipped, and then waits for the player or advances, as the line advance setting chooses.
  - Accept: A test line with a 4 s clip shows for 4 s; with the wait setting it stays 60 s more without input, and with the advance setting it advances within one tick of the clip's end.
  - Refs: ENG-GOAL-016
- **ENG-DLG-046** (MUST): The skip command ends the current line at once and stops its clip.
  - Accept: A skip UI command 1 s into a test line with a 4 s clip shows the next element in the runtime's next step, and the clip's playback stops.
- **ENG-DLG-047** (MUST): A bark's lines advance on their own, whatever the line advance setting is.
  - Accept: With the wait setting, a test bark of two lines without clips and 20 characters each, with the reading time above, ends after 4 s ± one tick with no input.
- **ENG-DLG-048** (MUST): Starting a conversation with a barking NPC cuts its bark off.
  - Accept: Starting a conversation with a test NPC 1 s into a two-line bark stops the bark, and its second line never shows.
- **ENG-DLG-049** (MUST): `say` does nothing for an NPC that is barking, in a conversation, not live, or inert.
  - Accept: `say` on a test NPC in each of these four states starts no bark and logs one debug entry each.
- **ENG-DLG-050** (MUST): The engine registers the query functions and effect types of Queries and effects.
  - Accept: The test game has a test for each one, with an NPC that is live, one that is stored, and one that is absent. Query functions return the table's value for the absent one, and effects do nothing and log a warning (ENG-ENT, Entities that aren't loaded).
- **ENG-DLG-051** (MUST): Entering a step queues the step's effects, whether a `set_step` or a step transition entered it.
  - Accept: A test step with `give_item(letter)`, entered once by `set_step` and once by a step transition in a second run, gives the letter once in each run.
- **ENG-DLG-052** (MUST): A quest whose step an effect set in a tick takes no step transition in that tick.
  - Accept: `set_step` to a test step whose step transition holds leaves the quest at that step for the rest of the tick, and it advances in the next tick, both when a topic's `do` sets it in pre-tick and when a tick-phase effect sets it. `set_step` twice to a step that gives one item and has journal text gives one item and adds one journal entry.
- **ENG-DLG-053** (MUST): Entering a step with journal text again adds another entry, and the journal lists entries in the order they were added.
  - Accept: A test quest that enters steps A, B, and A again lists three entries, in the order A, B, A.
- **ENG-DLG-054** (MUST): Setting a step of a finished repeatable quest starts it again, removes its journal entries, and keeps its variables.
  - Accept: `set_step` on a finished repeatable test quest sets the step, leaves only the new step's journal entry, and leaves the quest's variables unchanged.
- **ENG-DLG-055** (MUST): A finished quest whose end step no longer exists stays finished, and `quest_at` is false for all its steps.
  - Accept: Loading a save of a finished test quest after removing its end step gives `quest_finished` true and `quest_at` false for each remaining step, logs one warning, and a later `set_step` on it does nothing.
- **ENG-DLG-056** (MUST): The quest kind rejects a quest with no end step, an end step with step transitions, and a step transition to a step the quest lacks.
  - Accept: Three test quests, one with each fault, fail the cook with an error each at the offending field.
- **ENG-DLG-057** (MUST): A game that doesn't set the leave text fails at startup, and every other game setting of this spec takes its default.
  - Accept: The test game registered without a leave text stops at startup with an error naming the setting; registered with only a leave text, it reports the defaults of Game settings.
- **ENG-DLG-058** (MUST): Quest states and the journal survive a save and load.
  - Accept: After starting one test quest, finishing another, and adding three journal entries, saving and loading gives the same answers to `quest_at`, `quest_started`, and `quest_finished`, and the same journal.
- **ENG-DLG-059** (MUST): Using `told` on a per-entity topic, or `told_by` on a shared one, is invalid content.
  - Accept: A test condition of each kind fails the cook with an error at the call.
- **ENG-DLG-060** (MUST): Line text runs to the end of its line, less its tag, and only a line that starts with `//` is a comment.
  - Accept: A test line `speaker: see http://example.org // later` shows that whole text, and the tagging command appends its tag after `later`. A choice `"Say \"hi\""` shows `Say "hi"`.
- **ENG-DLG-061** (MUST): A dialogue entry can be replaced but not patched.
  - Accept: A test mod whose dialogue file starts an entry with `dialogue <id> patch` for a game dialogue entry is disabled with a syntax error naming that line. The same mod with `dialogue <id> replace` loads, and the game entry's topics are the mod's.
  - Refs: ADR-0031
- **ENG-DLG-062** (MUST): Dialogue blocks nested beyond the limit are a syntax error, not a stack overflow.
  - Accept: A test file whose `if` blocks nest 32 levels deep parses. One with 33 levels and one with 5,000 each report one syntax error at the first line that is too deep.

## Open questions

None.

## References

- [Yarn Spinner documentation](https://docs.yarnspinner.dev/): screenplay-like dialogue with indentation-scoped options, and line tags that a tool appends to the source.
- [Writing with Ink](https://github.com/inkle/ink/blob/master/Documentation/WritingWithInk.md): marker-based choices and gathers, the alternative syntax considered.
