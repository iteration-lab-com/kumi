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

ActiveRecord::Schema[8.1].define(version: 2026_12_29_000000) do
  create_table "canned_responses", force: :cascade do |t|
    t.integer "org_id", null: false
    t.string "title", null: false
    t.text "body", null: false
    t.index ["org_id", "title"], name: "index_canned_responses_on_org_id_and_title", unique: true
  end

  create_table "organizations", force: :cascade do |t|
    t.string "name", null: false
  end

  create_table "replies", force: :cascade do |t|
    t.integer "ticket_id", null: false
    t.integer "author_id", null: false
    t.text "body", null: false
    t.boolean "internal", default: false, null: false
    t.integer "created_at", null: false
    t.index ["ticket_id", "id"], name: "index_replies_on_ticket_id_and_id"
  end

  create_table "sla_policies", force: :cascade do |t|
    t.integer "org_id", null: false
    t.string "priority", null: false
    t.integer "resolve_hours", null: false
    t.index ["org_id", "priority"], name: "index_sla_policies_on_org_id_and_priority", unique: true
  end

  create_table "tags", force: :cascade do |t|
    t.integer "org_id", null: false
    t.string "name", null: false
    t.index ["org_id", "name"], name: "index_tags_on_org_id_and_name", unique: true
  end

  create_table "ticket_tags", primary_key: ["ticket_id", "tag_id"], force: :cascade do |t|
    t.integer "ticket_id", null: false
    t.integer "tag_id", null: false
    t.index ["tag_id", "ticket_id"], name: "index_ticket_tags_on_tag_id_and_ticket_id"
  end

  create_table "tickets", force: :cascade do |t|
    t.integer "org_id", null: false
    t.integer "customer_id", null: false
    t.integer "assignee_id"
    t.string "subject", null: false
    t.text "body", null: false
    t.string "status", null: false
    t.string "priority", null: false
    t.integer "created_at", null: false
    t.integer "updated_at", null: false
    t.index ["assignee_id", "id"], name: "index_tickets_on_assignee_id_and_id"
    t.index ["customer_id", "id"], name: "index_tickets_on_customer_id_and_id"
    t.index ["org_id", "id"], name: "index_tickets_on_org_id_and_id"
  end

  create_table "users", force: :cascade do |t|
    t.integer "org_id", null: false
    t.string "email", null: false
    t.string "name", null: false
    t.string "role", null: false
    t.index ["email"], name: "index_users_on_email", unique: true
    t.index ["org_id", "id"], name: "index_users_on_org_id_and_id"
  end

  add_foreign_key "canned_responses", "organizations", column: "org_id"
  add_foreign_key "replies", "tickets"
  add_foreign_key "replies", "users", column: "author_id"
  add_foreign_key "sla_policies", "organizations", column: "org_id"
  add_foreign_key "tags", "organizations", column: "org_id"
  add_foreign_key "ticket_tags", "tags"
  add_foreign_key "ticket_tags", "tickets"
  add_foreign_key "tickets", "organizations", column: "org_id"
  add_foreign_key "tickets", "users", column: "assignee_id"
  add_foreign_key "tickets", "users", column: "customer_id"
  add_foreign_key "users", "organizations", column: "org_id"
end
