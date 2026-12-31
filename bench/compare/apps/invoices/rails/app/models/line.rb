class Line < ApplicationRecord
  MAX_DESCRIPTION = 200
  MAX_QUANTITY = 1000
  MAX_UNIT_PRICE = 10000000 # bench-edit

  belongs_to :invoice

  normalizes :description, with: ->(description) { description.strip }

  validates :description, length: { in: 1..MAX_DESCRIPTION }
  validates :quantity, numericality: { only_integer: true, in: 1..MAX_QUANTITY }
  validates :unit_price, numericality: { only_integer: true, in: 0..MAX_UNIT_PRICE }
  validate :values_have_their_json_types

  scope :with_amount, -> { select("lines.*", "quantity * unit_price AS amount") }

  private
    # Active Record would cast the number 5 to the description "5" and the text "3" to the quantity 3.
    def values_have_their_json_types
      errors.add(:description, :invalid) unless description_before_type_cast.is_a?(String)
      errors.add(:quantity, :not_an_integer) unless quantity_before_type_cast.is_a?(Integer)
      errors.add(:unit_price, :not_an_integer) unless unit_price_before_type_cast.is_a?(Integer)
    end
end
