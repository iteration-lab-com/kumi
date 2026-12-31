class CreateHelpdesk < ActiveRecord::Migration[8.1]
  def change
    create_table :organizations do |t|
      t.string :name, null: false
    end

    create_table :users do |t|
      t.references :org, null: false, foreign_key: { to_table: :organizations }, index: false
      t.string :email, null: false, index: { unique: true }
      t.string :name, null: false
      t.string :role, null: false
      t.index [ :org_id, :id ]
    end

    # Times are integers: Unix time in milliseconds.
    create_table :tickets do |t|
      t.references :org, null: false, foreign_key: { to_table: :organizations }, index: false
      t.references :customer, null: false, foreign_key: { to_table: :users }, index: false
      t.references :assignee, foreign_key: { to_table: :users }, index: false
      t.string :subject, null: false
      t.text :body, null: false
      t.string :status, null: false
      t.string :priority, null: false
      t.integer :created_at, null: false
      t.integer :updated_at, null: false
      t.index [ :org_id, :id ]
      t.index [ :customer_id, :id ]
      t.index [ :assignee_id, :id ]
    end

    create_table :replies do |t|
      t.references :ticket, null: false, foreign_key: true, index: false
      t.references :author, null: false, foreign_key: { to_table: :users }, index: false
      t.text :body, null: false
      t.boolean :internal, null: false, default: false
      t.integer :created_at, null: false
      t.index [ :ticket_id, :id ]
    end

    create_table :tags do |t|
      t.references :org, null: false, foreign_key: { to_table: :organizations }, index: false
      t.string :name, null: false
      t.index [ :org_id, :name ], unique: true
    end

    create_table :ticket_tags, primary_key: [ :ticket_id, :tag_id ] do |t|
      t.references :ticket, null: false, foreign_key: true, index: false
      t.references :tag, null: false, foreign_key: true, index: false
      t.index [ :tag_id, :ticket_id ]
    end

    create_table :canned_responses do |t|
      t.references :org, null: false, foreign_key: { to_table: :organizations }, index: false
      t.string :title, null: false
      t.text :body, null: false
      t.index [ :org_id, :title ], unique: true
    end

    create_table :sla_policies do |t|
      t.references :org, null: false, foreign_key: { to_table: :organizations }, index: false
      t.string :priority, null: false
      t.integer :resolve_hours, null: false
      t.index [ :org_id, :priority ], unique: true
    end
  end
end
