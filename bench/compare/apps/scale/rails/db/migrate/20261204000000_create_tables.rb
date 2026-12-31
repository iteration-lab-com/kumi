class CreateTables < ActiveRecord::Migration[8.1]
  def change
    create_table :invoices do |t|
      t.integer :owner_id, null: false
      t.integer :amount, null: false
      t.text :note, null: false
    end

    create_table :contracts do |t|
      t.integer :owner_id, null: false
      t.integer :amount, null: false
      t.text :note, null: false
    end

    create_table :customers do |t|
      t.integer :owner_id, null: false
      t.integer :amount, null: false
      t.text :note, null: false
    end

    create_table :products do |t|
      t.integer :owner_id, null: false
      t.integer :amount, null: false
      t.text :note, null: false
    end

    create_table :orders do |t|
      t.integer :owner_id, null: false
      t.integer :amount, null: false
      t.text :note, null: false
    end

    create_table :payments do |t|
      t.integer :owner_id, null: false
      t.integer :amount, null: false
      t.text :note, null: false
    end

    create_table :refunds do |t|
      t.integer :owner_id, null: false
      t.integer :amount, null: false
      t.text :note, null: false
    end

    create_table :subscriptions do |t|
      t.integer :owner_id, null: false
      t.integer :amount, null: false
      t.text :note, null: false
    end

    create_table :plans do |t|
      t.integer :owner_id, null: false
      t.integer :amount, null: false
      t.text :note, null: false
    end

    create_table :credits do |t|
      t.integer :owner_id, null: false
      t.integer :amount, null: false
      t.text :note, null: false
    end

    create_table :ledger do |t|
      t.text :source, null: false
      t.integer :ref_id, null: false
      t.integer :amount, null: false
      t.text :note, null: false
      t.index [ :source, :ref_id ], name: "ledger_ref"
    end
  end
end
