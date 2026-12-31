class CreateInvoicing < ActiveRecord::Migration[8.1]
  def change
    create_table :users do |t|
      t.string :email, null: false, index: { unique: true }
      t.string :name, null: false
    end

    create_table :customers do |t|
      t.references :owner, null: false, foreign_key: { to_table: :users }, index: false
      t.string :name, null: false
      t.string :email, null: false
      t.index [ :owner_id, :id ]
    end

    create_table :invoices do |t|
      t.references :owner, null: false, foreign_key: { to_table: :users }, index: false
      t.references :customer, null: false, foreign_key: true, index: false
      t.string :status, null: false
      t.integer :total, null: false
      t.integer :created_ms, null: false
      t.index [ :owner_id, :id ]
    end

    create_table :lines do |t|
      t.references :invoice, null: false, foreign_key: true
      t.string :description, null: false
      t.integer :quantity, null: false
      t.integer :unit_price, null: false
    end
  end
end
