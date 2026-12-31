class CreateBoard < ActiveRecord::Migration[8.1]
  def change
    create_table :users do |t|
      t.string :email, null: false, index: { unique: true }
      t.string :name, null: false
    end

    create_table :boards do |t|
      t.string :name, null: false
      t.integer :version, null: false
    end

    create_table :tasks do |t|
      t.references :board, null: false, foreign_key: true, index: false
      t.references :assignee, null: false, foreign_key: { to_table: :users }, index: false
      t.string :status, null: false
      t.string :title, null: false
      t.index [ :board_id, :id ]
    end
  end
end
