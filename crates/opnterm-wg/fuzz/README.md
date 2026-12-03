# Fuzzing the `.conf` parser

`conf_parse` feeds any text to `opnterm_wg::config::parse`. It must never
panic, and a file it accepts must survive being written out and parsed
again. It needs nightly Rust and cargo-fuzz, so it is not part of CI:

```sh
cargo install cargo-fuzz
cd crates/opnterm-wg
cargo +nightly fuzz run conf_parse -- -max_total_time=300
```

The fixtures in `../tests/fixtures/` make a good starting corpus:

```sh
mkdir -p fuzz/corpus/conf_parse && cp tests/fixtures/*.conf fuzz/corpus/conf_parse/
```
