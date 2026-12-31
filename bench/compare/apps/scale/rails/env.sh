# Sourced by the scripts next to it.
# BUNDLE_PATH: where the gems are installed. In this folder by default, as the Dockerfile from
# `rails new` does; SCALE_GEMS names a folder that several copies of the app share, the way
# the checkouts on a developer's machine share one set of installed gems.
export BUNDLE_PATH="${SCALE_GEMS:-$PWD/vendor/bundle}"
