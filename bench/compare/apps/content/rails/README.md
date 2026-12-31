# The content site in Ruby on Rails

The site of [../SPEC.md](../SPEC.md) as a Rails team would ship it today: what `rails new` generates, Active Record models with associations, ERB views with a layout and partials, fragment caching in Solid Cache, Propshaft for the stylesheet, Turbo and Stimulus through the import map, Puma in production mode with the settings Rails generates.

```
app/controllers/application_controller.rb   as generated, plus the page for a record that is not found
app/controllers/concerns/paginated.rb       twenty to a page, ?page=N
app/controllers/articles_controller.rb      GET / and GET /articles/:slug
app/controllers/tags_controller.rb          GET /tags/:slug
app/controllers/search_controller.rb        GET /search (the rules for q and the edit marker)
app/controllers/ping_controller.rb          GET /ping
app/models/                                 Author, Article, Tag, ArticleTag
app/views/layouts/application.html.erb      the generated layout with the site's header and footer
app/views/articles/                         index, show, _article (the card)
app/views/tags/, search/, errors/, shared/  the tag page and the tag list, the search, the error page, the paging
app/assets/stylesheets/site.css             a copy of ../site.css, served by Propshaft with a digest in its name
config/routes.rb
db/migrate/…_create_site.rb                 the tables, for development and the tests
test/controllers/, test/fixtures/           the fourteen tests of the SPEC and their rows
start.sh                                    what run.sh, run-all-cores.sh and run-uncached.sh share
```

Everything else in the folder is what `rails new` wrote.

## Versions

Ruby 3.3.8 (the operating system's package, **built without YJIT**), Rails 8.1.4.1, Puma 8.1.4, the sqlite3 gem 2.10.2 (it brings its own SQLite), Solid Cache 1.0.10, Propshaft 1.3.2, importmap-rails 2.2.3, turbo-rails 2.0.23, stimulus-rails 1.3.4, bootsnap 1.26. For the check and the tests: RuboCop with rubocop-rails-omakase, Minitest. Exact versions in `Gemfile.lock`.

## How it was set up

```
rails new rails --name content --database=sqlite3 \
  --skip-action-mailer --skip-action-mailbox --skip-action-text --skip-active-job --skip-active-storage --skip-action-cable \
  --skip-jbuilder --skip-system-test \
  --skip-kamal --skip-thruster --skip-docker --skip-brakeman --skip-bundler-audit --skip-ci --skip-git --skip-keeps
```

- **Kept, because this is a site of pages: everything `rails new` gives a page.** The asset pipeline (Propshaft), the import map with Turbo and Stimulus, Solid Cache as the production cache store, bootsnap, RuboCop. The SPEC says an implementation ships a script only if its generator does, and then exactly that: Rails does.
- **Skipped: the frameworks the site does not use** (mail, storage, cable, Jbuilder, system tests) **and the deployment and CI tooling** (Kamal, Thruster, Docker, Brakeman, bundler-audit, CI).

After generating, besides writing the files in the list above:

- `config/master.key` and `config/credentials.yml.enc` were deleted (a key does not belong in a public repository; see `SECRET_KEY_BASE` below).
- **Active Job was switched back on** (`require "active_job/railtie"` in `config/application.rb`): Solid Cache defines a job, and without Active Job the app does not start in production. No job is ever queued.
- **Solid Queue was taken out again**: its line in the `Gemfile`, its database in `config/database.yml`, `config/queue.yml`, `config/recurring.yml`, `bin/jobs`, `db/queue_schema.rb`. The generator adds it whenever Solid Cache is added, and this site has no jobs.
- `config/database.yml`: the cache database's path comes from `CACHE_DATABASE`.
- `config/environments/production.rb`: one line, `config.action_controller.perform_caching = ENV["PERFORM_CACHING"] != "false"`, so that `run-uncached.sh` can switch fragment caching off. Unset, it is `true`, as generated.
- `app/views/layouts/application.html.erb`: `lang="en"` on `<html>`, the site's name where the generator wrote the app's, and the header, `<main>` and footer in the body. Everything the generator put into the head is still there: the CSRF and CSP tags, the icons, `stylesheet_link_tag :app`, `javascript_importmap_tags`.
- `test/test_helper.rb`: four helper methods.

`bundle lock --add-platform x86_64-linux aarch64-linux` was run so that the lock file installs on both.

## What renders the pages, and why

**ERB with a layout, partials and helpers**, which is what Rails generates and what its guides use.

- **The layout** is the generated one with the site's header and footer. Each view sets its title with `content_for :title`.
- **Partials**: `articles/_article` (the card), rendered as a collection by the listing, the tag page and the search; `tags/_list` (a list of tag links, used by the card and the article); `shared/_pages`.
- **Helpers**: `link_to` and the route helpers for every link, `form_with` for the search form, `pluralize` for "150 articles".
- **Active Record** for everything: `Article.cards` is a scope that selects the columns a card shows and `includes(:author, :tags)`, so the authors and the tags of a page of twenty are loaded in one query per association; `has_many :tags, -> { order(:id) }, through: :article_tags`; the search is `where(title_key: q...upper)`, a range, which is the two comparisons the SPEC asks for.
- **Paragraphs**: `Article#paragraphs` splits the body, and the view loops over it. (`simple_format` would also turn single line breaks into `<br>` and sanitise instead of escape; the SPEC wants each paragraph escaped in its own `<p>`.)
- **Pagination by hand** in a concern (`limit`, `offset`, `count`): the SPEC fixes the wording and the links of the paging, which a gem's helper would have to be overridden to produce.

## Caching

**Fragment caching is on, and that is Rails' default in production.** Three things make it so, and each is what Rails generates or documents:

1. `config.action_controller.perform_caching = true` in the generated `config/environments/production.rb` ("Turn on fragment caching in view templates").
2. `config.cache_store = :solid_cache_store` in the same file, with `config/cache.yml` and `db/cache_schema.rb`: `rails new` sets up Solid Cache, a cache kept in a SQLite database of its own, 256 MB at most.
3. The views ask for it the way the guides write them: the listing renders its cards with `render partial: "articles/article", collection: @articles, cached: true` (collection caching, [Caching with Rails](https://guides.rubyonrails.org/caching_with_rails.html)), and the article page wraps the article in `<% cache @article do %>` (as the Getting Started guide does for its product page).

So in the default start a card or an article that has been rendered once is read from the cache. What still happens on every request: routing, the controller, the queries for the list with its authors and tags (the relation is loaded before the cache is asked), one read of the cache for all twenty cards, the layout. On the article page a cache hit also saves the queries for the tags, because they are only run inside the cached block.

- **Every start begins with an empty cache.** `start.sh` copies an empty cache database next to the site's database, so no run inherits what an earlier run cached. The warm-up fills it, and filling costs more than rendering without a cache: every new fragment is a write to the cache's SQLite file, which all Puma workers share. A short run that asks for 2,000 different articles can therefore be slower with the cache than without it; a site that has been up for a while reads far more than it writes.
- **The tables have no `updated_at`** (the SPEC's schema), so a fragment's key is the record's id and the digest of its template: it changes when the template changes, not when the row does. Nothing is written while the site is measured, so that never shows; a real Rails app would have timestamps and get keys that change with the row.
- **`run-uncached.sh`** starts the same all-cores server with `PERFORM_CACHING=false`, which is the one line changed in `production.rb`. Its figures are the report's "Without a cache" table.
- **Not cached: whole responses.** Rails has no page caching in the framework any more, and HTTP caching in front is the proxy's work.
- **Conditional requests**: Rails puts a weak `ETag` on every page and answers a matching `If-None-Match` with `304`. The generated layout calls `csrf_meta_tags`, which gives every visitor a session, so each page also carries an encrypted session cookie and `cache-control: max-age=0, private, must-revalidate`. The load generator sends no `If-None-Match`.
- **Assets**: Propshaft puts a digest into every asset's name and Rails serves them with `cache-control: public, max-age=31556952` (a year), as generated.
- **Compiled templates** are kept in memory in production (ERB is compiled to Ruby methods once), and bootsnap caches the compiled Ruby files on disk.

## Queries per page

| Page | On the site's database | On the cache's |
|---|---|---|
| home | 5: the count, the twenty articles, their authors, their join rows, their tags | 1 read for the twenty cards (and a write for each one that was missing) |
| article | 3 on a cache hit: the article, its author, five more by the author. 4 on a miss: also its tags (one join) | 1 read (1 write on a miss) |
| tag | 6: the tag, the count, the twenty articles, their authors, their join rows, their tags | as home |
| search | 4: the articles, their authors, their join rows, their tags | as home |

## Choices, one line each

- **The full stack with `ActionController::Base`**; `/ping` alone is an `ActionController::API` controller, since it answers JSON and needs nothing else.
- **`rescue_from ActiveRecord::RecordNotFound`** renders `errors/show` in the layout with `404`; a page number that does not exist raises the same error. An address no route matches gets Rails' static `public/404.html`.
- **`find_by!(slug:)`** and `param: :slug` in the routes; `Article#to_param` returns the slug, so `link_to article.title, article` works.
- **The edit marker is in `SearchController`**: the rules for `q` are a constant and two lines there. A form object would be the next step for a search with more fields.
- **SQLite settings are Active Record's defaults** for every connection: `journal_mode=WAL`, `synchronous=NORMAL`, `foreign_keys=ON`, a busy timeout of 5000 ms, and three the SPEC does not have: `mmap_size` 128 MB, `journal_size_limit` 64 MB, `cache_size` 2000 pages. They are left as Rails sets them; SPEC.md says so.
- **`DATABASE_URL=sqlite3:$DB`** tells the app where the site's database is.
- **Puma as generated** (`config/puma.rb` untouched): one process, 3 threads, started with `bin/rails server` in the production environment, which is what the generated Dockerfile runs (there behind Thruster, which is left out, like every proxy in this benchmark; Thruster would compress the pages and cache the assets).
- **jemalloc is preloaded** when the machine has it, as the generated Dockerfile does.
- **Everything else in `config/environments/production.rb` is as generated**: eager loading, `force_ssl` with `assume_ssl` (so plain HTTP from the load generator is treated as if a TLS proxy stood in front), request logging at level `info` to standard output.
- **`SECRET_KEY_BASE` is a fixed placeholder** in `start.sh`. Rails does not start in production without one. It encrypts the session cookie, and nothing on this site reads a session.
- **`allow_browser versions: :modern`** stays, as generated. It refuses browsers it recognises as old; a client without a `User-Agent`, like the load generator, is let through.

## What a specialist might do differently, and why it was not done

- **A Ruby with YJIT.** This is the largest one. Rails turns YJIT on by default when Ruby has it, and the Ruby in the image Rails' Dockerfile starts from has it. The Ruby installed on the benchmark machine does not, and it is 3.3, not the current release. With a current Ruby with YJIT every Rails figure for requests per second would be higher. Results from this machine say so next to the numbers.
- **Not loading the associations when every card is in the cache.** `includes(:author, :tags)` runs its three queries before the cache is read. Loading them only for the cards that were missing is possible by hand and is not what the guides show.
- **Russian-doll caching of the whole listing**, or a cached "More by" list with a key that knows when an author publishes. With no `updated_at` in the schema there is nothing to build such keys from.
- **Dropping `csrf_meta_tags` from the layout**, since the site has no form that posts. It would save a session cookie on every response.
- **`config.log_level = :warn`**, or logging to a file asynchronously. Rails writes several lines per request in production by default; the default is kept.
- **Pagy or Kaminari** for the paging.
- **`--skip-javascript`**, since the pages need no script. Then nothing would be measured of what a generated Rails app sends; the SPEC keeps the default and counts its bytes.
- **More threads or workers by hand.** `run.sh` is Rails' default of 3 threads in one process; `run-all-cores.sh` is `WEB_CONCURRENCY=auto`, the setting the generated `config/puma.rb` names for using every processor.

## The scripts the harness calls

| Script | Command |
|---|---|
| `build.sh` | `bundle install` into `vendor/bundle`, `bootsnap precompile`, `assets:precompile`: the build steps of the generated Dockerfile. Then `db:schema:load:cache` into `storage/empty_cache.sqlite3` |
| `run.sh` | `RAILS_ENV=production bin/rails server --binding 127.0.0.1 --port $PORT` with `DATABASE_URL=sqlite3:$DB` and a fresh copy of the empty cache database |
| `run-all-cores.sh` | the same with `WEB_CONCURRENCY=auto`: one Puma worker per processor |
| `run-uncached.sh` | `run-all-cores.sh` with `PERFORM_CACHING=false` |
| `test.sh` | `bin/rails test` |
| `check.sh` | `bin/rubocop` |
| `deploy-files.sh` | lists what a server needs besides the app: the Ruby installation, jemalloc, the production gems |

The generated entrypoint creates the cache database on the first start with `db:prepare`. Here `build.sh` creates it, because `db:prepare` would also write Rails' own tables (`schema_migrations`, `ar_internal_metadata`) into the site's database, and the harness requires that file to hold exactly the tables of `../schema.sql`.

`.bundle/config` makes Bundler install into `vendor/bundle` and refuse to change the lock file. The harness's prepare step downloads the gems into `vendor/cache` (`bundle cache --no-install`), so that the timed build installs and compiles them without the network.

## The database

The measured server runs on the database the harness creates from `../schema.sql` and the shared seed, like every implementation; Rails only opens it. The migration describes the same tables in Rails' terms for development and the tests (`db/schema.rb` is what `bin/rails db:migrate` wrote from it). `article_tags` has the composite primary key `(tag_id, article_id)`, which Active Record reads from the schema.

## Tests

`bin/rails test`: Minitest integration tests (`ActionDispatch::IntegrationTest`) with fixtures and `assert_select`, the Rails default. The fixtures (30 articles from a loop in `articles.yml`) are loaded once, and each test runs in a transaction that is rolled back. All fourteen tests of the SPEC are there, and a fifteenth that the stylesheet is the shared one, byte for byte. The test environment has caching off (`:null_store`, as generated), so the tests exercise rendering; the cached path is exercised by the harness, which compares every page of the cached default start with the database, twice for some.
