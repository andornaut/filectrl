# Container tooling

`make check` uses stock Rust, Node and ShellCheck containers with read-only
source and writable container scratch. Full checks export no artifacts.

WORKAROUND: The npm override keeps [KaTeX](https://github.com/advisories/GHSA-238p-pmpm-9mq7)
at 0.19.1. Remove it when the Markdown CLI resolves a patched version on its own.
