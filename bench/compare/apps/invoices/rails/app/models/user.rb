class User < ApplicationRecord
  has_many :customers, foreign_key: :owner_id
  has_many :invoices, foreign_key: :owner_id
end
