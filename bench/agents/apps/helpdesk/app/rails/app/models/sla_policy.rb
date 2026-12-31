class SlaPolicy < ApplicationRecord
  belongs_to :org, class_name: "Organization"
end
