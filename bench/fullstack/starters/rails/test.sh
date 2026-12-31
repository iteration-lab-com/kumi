#!/bin/sh
# The migrations on the test database (which also writes db/schema.rb), then the tests. Arguments go
# to `bin/rails test`: ./test.sh test/models/user_test.rb
set -eu
cd "$(dirname "$0")"
RAILS_ENV=test bin/rails db:migrate
exec bin/rails test "$@"
