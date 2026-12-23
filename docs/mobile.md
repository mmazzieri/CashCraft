# The phone app

The phone app for Android and iOS is a project of its own, [CranePurse](https://github.com/mmazzieri/CranePurse): it was started here and moved there with its history in December 2026. What it does, how it shares the data file with a computer and how to build it: [its docs/mobile.md](https://github.com/mmazzieri/CranePurse/blob/main/docs/mobile.md).

It uses the same data file and the same engine. CranePurse takes `crates/engine` from this repository at one commit of `main`, so:

- a change to the data file, the imports or the operations is made here first, and reaches the phone when CranePurse moves to a newer commit;
- a data file brought to a newer format by the computer is refused by a phone app on an older engine, so a release that raises `SCHEMA_VERSION` is followed by one of CranePurse.
