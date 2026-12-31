class ApplicationRecord < ActiveRecord::Base
  primary_abstract_class

  # Times are integers here: Unix time in milliseconds.
  def self.now
    (Time.now.to_f * 1000).to_i
  end

  # What Active Record puts into `created_at` and `updated_at` by itself (when it saves a record, and for `touch`).
  def self.current_time_from_proper_timezone
    now
  end
end
