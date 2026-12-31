class User < ApplicationRecord
  ROLES = %w[ customer agent admin ]

  belongs_to :org, class_name: "Organization"

  def customer? = role == "customer"
end
