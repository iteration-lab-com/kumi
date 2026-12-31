# This file is auto-generated from the current state of the database. Instead
# of editing this file, please use the migrations feature of Active Record to
# incrementally modify your database, and then regenerate this schema definition.
#
# This file is the source Rails uses to define your schema when running `bin/rails
# db:schema:load`. When creating a new database, `bin/rails db:schema:load` tends to
# be faster and is potentially less error prone than running all of your
# migrations from scratch. Old migrations may fail to apply correctly if those
# migrations use external dependencies or application code.
#
# It's strongly recommended that you check this file into your version control system.

ActiveRecord::Schema[8.1].define(version: 2026_12_04_000000) do
  create_table "article_tags", primary_key: ["tag_id", "article_id"], force: :cascade do |t|
    t.integer "tag_id", null: false
    t.integer "article_id", null: false
    t.index ["article_id", "tag_id"], name: "index_article_tags_on_article_id_and_tag_id"
  end

  create_table "articles", force: :cascade do |t|
    t.string "slug", null: false
    t.integer "author_id", null: false
    t.string "title", null: false
    t.string "title_key", null: false
    t.text "summary", null: false
    t.text "body", null: false
    t.integer "published_ms", limit: 8, null: false
    t.index ["author_id", "id"], name: "index_articles_on_author_id_and_id"
    t.index ["slug"], name: "index_articles_on_slug", unique: true
    t.index ["title_key", "id"], name: "index_articles_on_title_key_and_id"
  end

  create_table "authors", force: :cascade do |t|
    t.string "name", null: false
    t.text "bio", null: false
  end

  create_table "tags", force: :cascade do |t|
    t.string "slug", null: false
    t.string "name", null: false
    t.index ["slug"], name: "index_tags_on_slug", unique: true
  end

  add_foreign_key "article_tags", "articles"
  add_foreign_key "article_tags", "tags"
  add_foreign_key "articles", "authors"
end
