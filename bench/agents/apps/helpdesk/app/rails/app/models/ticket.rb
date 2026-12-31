class Ticket < ApplicationRecord
  STATUSES = %w[ open pending closed ]
  PRIORITIES = %w[ low normal high urgent ]

  belongs_to :org, class_name: "Organization"
  belongs_to :customer, class_name: "User"
  belongs_to :assignee, class_name: "User", optional: true
  has_many :replies
  has_many :ticket_tags
  has_many :tags, through: :ticket_tags

  normalizes :subject, :body, with: ->(text) { text.strip }

  validates :subject, length: { in: 1..200 }
  validates :body, length: { in: 1..5000 }
  validates :status, inclusion: { in: STATUSES }
  validates :priority, inclusion: { in: PRIORITIES }
  validate :texts_are_text

  # A customer sees their own tickets, an agent or admin those of the organization.
  scope :visible_to, ->(user) { user.customer? ? where(customer_id: user.id) : where(org_id: user.org_id) }

  def closed? = status == "closed"

  # The ticket as it is in a list.
  def summary
    { id:, subject:, status:, priority:, customer_name: customer.name, assignee_name: assignee&.name, created_at: }
  end

  # The ticket as it is on its own.
  def details
    { id:, subject:, body:, status:, priority:, customer_id:, customer_name: customer.name, assignee_id:, assignee_name: assignee&.name, created_at:, updated_at: }
  end

  private
    # Active Record would cast the number 5 to the text "5".
    def texts_are_text
      %i[ subject body ].each { |name| errors.add(name, :invalid) unless read_attribute_before_type_cast(name).is_a?(String) }
    end
end
