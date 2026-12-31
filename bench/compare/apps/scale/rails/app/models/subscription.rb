class Subscription < ApplicationRecord
  scope :owned_by, ->(user_id) { where(owner_id: user_id) }
end
