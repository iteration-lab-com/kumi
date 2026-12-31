class Tag < ApplicationRecord
  belongs_to :org, class_name: "Organization"
  has_many :ticket_tags
  has_many :tickets, through: :ticket_tags
end
