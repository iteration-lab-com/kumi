class Account < ApplicationRecord
  MAX_EMAIL = 200 # bench-edit
  MAX_NAME = 100

  has_many :orders
  has_many :reports

  normalizes :email, with: ->(email) { email.strip.downcase }
  normalizes :name, with: ->(name) { name.strip }

  validates :email, length: { in: 3..MAX_EMAIL }, format: { with: /\A[^@]+@[^@]+\z/ }
  validates :name, length: { in: 1..MAX_NAME }
  validate :values_have_their_json_types

  private
    # Active Record would cast the number 5 to the name "5".
    def values_have_their_json_types
      errors.add(:email, :invalid) unless email_before_type_cast.is_a?(String)
      errors.add(:name, :invalid) unless name_before_type_cast.is_a?(String)
    end
end
