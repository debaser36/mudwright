---
id: ADR-0015
title: Gather an NPC's dialogue from topics that any dialogue entry can add
status: accepted
summary: An NPC's dialogue is the set of topics offered for its character entry, gathered from every dialogue entry and filtered by their conditions, not one tree that the character entry names.
depends: [ENG-GOAL, ENG-DATA, ENG-ENT, ADR-0008]
---

# ADR-0015: Gather an NPC's dialogue from topics that any dialogue entry can add

## Context

The dialogue and quests spec (ENG-DLG) defines the dialogue syntax that ADR-0008 requires. Before the syntax can be designed, it must be settled how an NPC's dialogue is put together. The answer shapes every dialogue file, so changing it later means rewriting all dialogue. The forces:

- An entry is the unit a mod replaces (ENG-DATA, Files and entries). Whatever holds an NPC's dialogue is what two mods conflict over when both change it (ENG-GOAL-021; per field path since ADR-0031).
- Quests add lines to NPCs who have nothing else to do with the quest, and authors want those lines next to the quest's other content (authoring productivity, rank 2).
- Running state refers to sub-entries by ID (ENG-DATA, Hot reload), so the structure needs stable points for a conversation to resume from.
- ENG-ENT expected the character kind to get a dialogue field from this spec.

Existing tools split two ways. Ink and Yarn Spinner write a conversation as one script with a start point. Gothic and Morrowind instead gather an NPC's choices from many separately defined pieces, each with its own condition. No external research was run: the choice depends on this engine's mod and content rules, not on external facts.

## Options

### Topics, gathered from any entry

Each topic names the character entry it belongs to and has a condition. A conversation's top level shows every topic for that NPC whose condition holds. Inside a topic, lines and choices branch as in a tree.

- Pros: A quest or mod adds a topic to any NPC without replacing an entry, so the most common change mods make doesn't conflict. A quest's lines for many NPCs sit in one file with the quest. A single tree is still one topic.
- Cons: The runtime gathers, filters, and orders topics. No file shows an NPC's whole menu, so the editor must assemble it. Menu order needs a rule that works across entries.

### One tree per NPC

The character entry names a dialogue entry with a start node, and everything branches from there.

- Pros: The simplest runtime, and one file shows the whole conversation.
- Cons: Every quest that gives the smith a line edits the smith's dialogue entry, so two mods that do so always conflict. Quest lines are scattered over NPC files.

### One tree per NPC, with hub add-ons

As above, plus marked hub nodes that other entries can add choices to.

- Pros: One readable main file, with additions possible.
- Cons: Two mechanisms where topics need one. Authors must predict where hubs are needed, and a mod can add only where the game left a hub.

## Decision

An NPC's dialogue is the set of topics offered for its character entry, gathered from every dialogue entry and filtered by their conditions.

The deciding reason: it is the only option where adding a line to an NPC, the most common dialogue change in quests and mods, needs no entry replacement. That avoids mod conflicts without per-field merging (later added by ADR-0031), and keeps a quest's lines together (authoring productivity, rank 2). The runtime cost of gathering topics is small next to that (simplicity, rank 1).

## Consequences

- Required: ENG-DLG defines the topic, how a topic names its character entry, how the topic menu is gathered and ordered, and how a conversation returns to it.
- Required: the editor spec gives the character view a list of every topic offered for that character, across files and mods.
- ENG-ENT's character kind gets no dialogue field: topics name their character instead.
- Easier: mods and quests add dialogue to existing NPCs without replacing entries.
- Harder: an author can't read an NPC's whole menu in one file, and topics for several character entries need one topic each.
