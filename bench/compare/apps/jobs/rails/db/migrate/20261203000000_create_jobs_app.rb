# The tables of ../schema.sql in Rails' terms, for development and the tests. The measured
# server runs on a database that already has them (seed.sh): there this migration changes
# nothing and only the next one adds tables.
class CreateJobsApp < ActiveRecord::Migration[8.1]
  def change
    return if table_exists?(:accounts)

    create_table :accounts do |t|
      t.string :email, null: false, index: { unique: true }
      t.string :name, null: false
      t.integer :created_ms, null: false
      t.integer :last_seen_ms, null: false
      t.integer :welcomed, null: false
      t.integer :dormant, null: false
      t.index [ :dormant, :last_seen_ms ]
    end

    create_table :orders do |t|
      t.references :account, null: false, foreign_key: true, index: false
      t.integer :amount, null: false
      t.index [ :account_id, :id ]
    end

    create_table :reports do |t|
      t.references :account, null: false, foreign_key: true, index: false
      t.string :status, null: false
      t.integer :queued_ms, null: false
      t.integer :done_ms
      t.integer :orders
      t.integer :total
      t.integer :runs, null: false
      t.index [ :account_id, :id ]
    end

    create_table :sweeps do |t|
      t.integer :ran_ms, null: false
      t.integer :marked, null: false
    end
  end
end
