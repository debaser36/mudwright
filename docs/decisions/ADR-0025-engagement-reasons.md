---
id: ADR-0025
title: Make engagement a set of reasons, each added and removed by its own engager
status: accepted
summary: The transient Engaged component holds a set of named engagement reasons, such as conversation and combat; an NPC is engaged while the set isn't empty, and each engager removes only its own reason.
depends: [ENG-SIM, ENG-DLG]
---

# ADR-0025: Make engagement a set of reasons, each added and removed by its own engager

## Context

An engaged NPC takes full simulation first (ENG-SIM, Selection for full simulation). ENG-SIM defined engagement as a transient `Engaged` component that "whatever engages it sets and clears", and ENG-DLG removed it from every participant when a conversation ended.

The combat spec (ENG-CMB) engages NPCs while they fight, and game code may engage them too. With one flag, any engager clears the others' engagement:

- A conversation that ends while its NPC still fights removes `Engaged`, and the fighting NPC can lose full simulation mid-fight.
- A `calm` effect at the end of a surrender dialogue returns the NPC to Calm, and combat's clearing un-engages an NPC that is still in the conversation.

The review of ENG-CMB found this.

## Options

### A set of reasons

`Engaged` holds named reasons. Each engager adds its own and removes only that one; the NPC is engaged while the set isn't empty.

- Pros: correct for any number of engagers, including a game's own. One small component.
- Cons: wording changes in two accepted docs; every engager must name its reason.

### Combat works around the flag

Combat sets `Engaged` again every tick while it fights, and clears it only if the NPC isn't in a conversation.

- Pros: no change to accepted docs.
- Cons: combat must know about conversations, game engagement is still clobbered, and a conversation ending mid-fight still drops the flag for up to a tick.

### A counter

`Engaged` counts engagers, and each adds or subtracts one.

- Pros: as small as a flag.
- Cons: an unbalanced add or remove, such as one lost on a load, leaves the count wrong with no way to tell who holds it; reasons can be checked and debugged by name.

## Decision

A set of reasons. Engagement is shared by several engagers by nature, and naming each one's share makes the component correct and debuggable without any engager knowing about the others. The engine's reasons are `conversation` (ENG-DLG) and `combat` (ENG-CMB); a game adds its own names.

Marking an NPC inert still removes `Engaged` with every reason, since an inert NPC needs no simulation (ENG-SIM, Inert NPCs).

## Consequences

- ENG-SIM, Selection for full simulation, defines engagement reasons; ENG-DLG's conversations add and remove the `conversation` reason, and restore it on load.
- ENG-CMB adds and removes the `combat` reason, and restores it on load from saved combat states.
- `Engaged` stays transient: each engager adds its reason again after a load, as before.
