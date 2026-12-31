class Invoice < ApplicationRecord
  belongs_to :owner, class_name: "User"
  belongs_to :customer
  has_many :lines

  scope :owned_by, ->(user_id) { where(owner_id: user_id) }
  scope :with_customer, -> { joins(:customer).select("invoices.*", "customers.name AS customer_name", "customers.email AS customer_email") }
end
