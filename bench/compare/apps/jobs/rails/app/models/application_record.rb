class ApplicationRecord < ActiveRecord::Base
  primary_abstract_class

  # The server's clock in Unix milliseconds, which is how this app's tables keep time.
  def self.now_ms
    (Time.now.to_f * 1000).to_i
  end
end
