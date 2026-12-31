#!/bin/sh
# Prints, one path per line, what a server needs besides the app's own files: the Ruby
# installation (the interpreter, its shared library, the standard library, RubyGems and the
# default gems), jemalloc when run.sh uses it, and the gems of the production group with their
# compiled extensions. The harness adds up their sizes.
set -eu
cd "$(dirname "$0")"
. ./env.sh
ruby -e '
  c = RbConfig::CONFIG
  puts RbConfig.ruby, File.join(c["archlibdir"], c["LIBRUBY_SO"]), c["rubylibdir"], c["rubyarchdir"], c["vendordir"]
  puts File.dirname(Gem.default_specifications_dir, 2)
'
jemalloc="/usr/lib/$(uname -m)-linux-gnu/libjemalloc.so.2"
if [ -e "$jemalloc" ]; then echo "$jemalloc"; fi
BUNDLE_WITHOUT=development:test bundle exec ruby -e '
  Bundler.load.specs.each do |spec|
    puts spec.full_gem_path, spec.loaded_from
    puts spec.extension_dir if spec.extensions.any?
  end
'
