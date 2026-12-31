class Article < ApplicationRecord
  belongs_to :author
  has_many :article_tags
  has_many :tags, -> { order(:id) }, through: :article_tags

  # What a card shows, with its author and tags loaded for the whole list at once. The body is left in the database.
  scope :cards, -> { select(:id, :slug, :title, :summary, :published_ms, :author_id).includes(:author, :tags) }

  # Titles that start with `prefix` (lower case): from the prefix up to, not including, the prefix with its last
  # character raised by one. A range on the index of title_key.
  scope :title_starting_with, ->(prefix) { where(title_key: prefix...(prefix[0...-1] + prefix[-1].ord.succ.chr)) }

  def to_param
    slug
  end

  def published_on
    Time.at(published_ms / 1000).utc.to_date
  end

  # Paragraphs are separated by an empty line.
  def paragraphs
    body.split("\n\n")
  end
end
