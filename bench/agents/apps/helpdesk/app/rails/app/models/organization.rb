class Organization < ApplicationRecord
  has_many :users, foreign_key: :org_id
  has_many :tickets, foreign_key: :org_id
  has_many :tags, foreign_key: :org_id
  has_many :canned_responses, foreign_key: :org_id
  has_many :sla_policies, foreign_key: :org_id
end
