# The tables of ../schema.sql in Rails' terms, for development and the tests. The measured server
# runs on the database the harness creates from schema.sql.
class CreateSite < ActiveRecord::Migration[8.1]
  def change
    create_table :authors do |t|
      t.string :name, null: false
      t.text :bio, null: false
    end

    create_table :articles do |t|
      t.string :slug, null: false, index: { unique: true }
      t.references :author, null: false, foreign_key: true, index: false
      t.string :title, null: false
      t.string :title_key, null: false
      t.text :summary, null: false
      t.text :body, null: false
      t.integer :published_ms, null: false, limit: 8
      t.index [ :author_id, :id ]
      t.index [ :title_key, :id ]
    end

    create_table :tags do |t|
      t.string :slug, null: false, index: { unique: true }
      t.string :name, null: false
    end

    create_table :article_tags, primary_key: [ :tag_id, :article_id ] do |t|
      t.references :tag, null: false, foreign_key: true, index: false
      t.references :article, null: false, foreign_key: true, index: false
      t.index [ :article_id, :tag_id ]
    end
  end
end
