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
  create_table "contracts", force: :cascade do |t|
    t.integer "owner_id", null: false
    t.integer "amount", null: false
    t.text "note", null: false
  end

  create_table "credits", force: :cascade do |t|
    t.integer "owner_id", null: false
    t.integer "amount", null: false
    t.text "note", null: false
  end

  create_table "customers", force: :cascade do |t|
    t.integer "owner_id", null: false
    t.integer "amount", null: false
    t.text "note", null: false
  end

  create_table "invoices", force: :cascade do |t|
    t.integer "owner_id", null: false
    t.integer "amount", null: false
    t.text "note", null: false
  end

  create_table "ledger", force: :cascade do |t|
    t.text "source", null: false
    t.integer "ref_id", null: false
    t.integer "amount", null: false
    t.text "note", null: false
    t.index ["source", "ref_id"], name: "ledger_ref"
  end

  create_table "orders", force: :cascade do |t|
    t.integer "owner_id", null: false
    t.integer "amount", null: false
    t.text "note", null: false
  end

  create_table "payments", force: :cascade do |t|
    t.integer "owner_id", null: false
    t.integer "amount", null: false
    t.text "note", null: false
  end

  create_table "plans", force: :cascade do |t|
    t.integer "owner_id", null: false
    t.integer "amount", null: false
    t.text "note", null: false
  end

  create_table "products", force: :cascade do |t|
    t.integer "owner_id", null: false
    t.integer "amount", null: false
    t.text "note", null: false
  end

  create_table "refunds", force: :cascade do |t|
    t.integer "owner_id", null: false
    t.integer "amount", null: false
    t.text "note", null: false
  end

  create_table "subscriptions", force: :cascade do |t|
    t.integer "owner_id", null: false
    t.integer "amount", null: false
    t.text "note", null: false
  end
end
