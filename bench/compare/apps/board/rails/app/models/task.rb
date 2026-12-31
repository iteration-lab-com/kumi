class Task < ApplicationRecord
  STATUSES = %w[ todo doing done ].freeze
  MAX_TITLE = 200 # bench-edit

  belongs_to :board
  belongs_to :assignee, class_name: "User"

  normalizes :title, with: ->(title) { title.strip }

  validates :status, inclusion: { in: STATUSES }
  validates :title, length: { in: 1..MAX_TITLE }
  validate :values_have_their_json_types

  scope :with_assignee, -> { joins(:assignee).select("tasks.*", "users.name AS assignee_name") }

  # After a change is committed, every open page of the board gets this task again as a
  # Turbo Stream that replaces it (app/views/tasks/_task.html.erb), rendered in a job.
  broadcasts_to :board

  # The assignee's name: from the board's join when the task was loaded with it, otherwise from the user.
  def assignee_name
    has_attribute?(:assignee_name) ? self[:assignee_name] : assignee.name
  end

  private
    # Active Record would cast the number 5 to the title "5" and the number 2 to the status "2".
    def values_have_their_json_types
      errors.add(:status, :invalid) unless status_before_type_cast.is_a?(String)
      errors.add(:title, :invalid) unless title_before_type_cast.is_a?(String)
    end
end
