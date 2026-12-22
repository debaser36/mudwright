# Licensing

Mudwright's source is public, but it isn't open source yet: it's under the Business Source License 1.1 in [LICENSE](LICENSE), with a grant that makes it free for most games. This page sums up what LICENSE says; where the two differ, LICENSE wins. The decision behind it is ADR-0037.

## Free

- Learning, prototyping, testing, and any other use that isn't production use.
- Making, publishing, and selling a game until its gross revenue reaches US$1,000,000 in total, across its whole life.
- Playing a game made with Mudwright, and making mods with the tools it ships, whatever the game earns.

## Commercial license

- A game whose gross revenue passes US$1,000,000 needs a commercial license. Its standard royalty is 4% of the game's gross revenue above the first US$1,000,000. Gross revenue is counted before the store's or platform's cut, and includes sales, downloadable content, in-game purchases, advertising, and publisher advances; LICENSE defines it exactly.
- A game's expansions, downloadable content, demos, ports, and editions count as one game.
- Offering Mudwright, or an engine, framework, or tool built from it, to others needs a commercial license, whatever it earns.
- Payment and reporting terms are in the commercial license agreement. Contact: <nico.burkholder@web.de>.

## Becoming open source

Each version becomes available under the MIT license, or at your option the Apache License 2.0, four years after it is first published. From then on, that version is free for any use.

## Shipping a game

Ship a copy of [LICENSE](LICENSE) and [THIRD-PARTY-NOTICES.txt](THIRD-PARTY-NOTICES.txt) with the game. The notices list the third-party libraries, the font, and the shader code inside Mudwright, each under its own license, and say where the source of the MPL-2.0 library symphonia is available.

## Contributions

Pull requests aren't accepted yet; issues are welcome.
