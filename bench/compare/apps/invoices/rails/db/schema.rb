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

ActiveRecord::Schema[8.1].define(version: 2026_12_03_000000) do
  create_table "customers", force: :cascade do |t|
    t.integer "owner_id", null: false
    t.string "name", null: false
    t.string "email", null: false
    t.index ["owner_id", "id"], name: "index_customers_on_owner_id_and_id"
  end

  create_table "invoices", force: :cascade do |t|
    t.integer "owner_id", null: false
    t.integer "customer_id", null: false
    t.string "status", null: false
    t.integer "total", null: false
    t.integer "created_ms", null: false
    t.index ["owner_id", "id"], name: "index_invoices_on_owner_id_and_id"
  end

  create_table "lines", force: :cascade do |t|
    t.integer "invoice_id", null: false
    t.string "description", null: false
    t.integer "quantity", null: false
    t.integer "unit_price", null: false
    t.index ["invoice_id"], name: "index_lines_on_invoice_id"
  end

  create_table "users", force: :cascade do |t|
    t.string "email", null: false
    t.string "name", null: false
    t.index ["email"], name: "index_users_on_email", unique: true
  end

  add_foreign_key "customers", "users", column: "owner_id"
  add_foreign_key "invoices", "customers"
  add_foreign_key "invoices", "users", column: "owner_id"
  add_foreign_key "lines", "invoices"
end
