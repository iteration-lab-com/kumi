class Reply < ApplicationRecord
  belongs_to :ticket
  belongs_to :author, class_name: "User"

  normalizes :body, with: ->(body) { body.strip }

  validates :body, length: { in: 1..5000 }
  validate :values_have_their_json_types

  scope :in_order, -> { order(:created_at, :id) }
  scope :notes, -> { where(internal: true) }
  # Internal notes are for agents and admins only.
  scope :visible_to, ->(user) { user.customer? ? where(internal: false) : all }

  def details
    { id:, author_id:, author_name: author.name, body:, internal:, created_at: }
  end

  private
    # Active Record would cast the number 5 to the text "5" and the text "yes" to true.
    def values_have_their_json_types
      errors.add(:body, :invalid) unless body_before_type_cast.is_a?(String)
      errors.add(:internal, :invalid) unless internal_before_type_cast.in?([ true, false, 0, 1 ])
    end
end
