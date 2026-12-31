class Customer < ApplicationRecord
  belongs_to :owner, class_name: "User"
  has_many :invoices
end
