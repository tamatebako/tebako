# frozen_string_literal: true

# The pure-Ruby hello for the wasm32-wasi target (spec 17 §1a): no gems,
# no native extensions, no sockets, no threads, no process spawn — the
# preview1 boundaries. Press it once for `--platform wasm32-wasi` and
# hand the payload `.tfs` to any wasm host with the runtime pair.
puts "hello from tebako on wasm32-wasi"
puts "argv: #{ARGV.join(' ')}" unless ARGV.empty?
