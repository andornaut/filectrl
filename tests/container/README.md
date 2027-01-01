# Container tooling

`make check` runs Rust, Node and ShellCheck in stock containers. The checkout
is read-only. Each container writes to temporary storage and exports no artifacts.

WORKAROUND: The npm override keeps [KaTeX](https://github.com/advisories/GHSA-238p-pmpm-9mq7)
at 0.19.1. Remove it when the Markdown CLI resolves a patched version on its own.
