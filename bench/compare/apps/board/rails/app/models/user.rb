class User < ApplicationRecord
  has_many :tasks, foreign_key: :assignee_id
end
