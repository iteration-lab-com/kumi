Rails.application.routes.draw do
  # 200 when the app has booted, 500 when it has not.
  get "health" => "rails/health#show", as: :rails_health_check

  # Every file of config/routes/ is drawn, so a feature can keep its routes in a file of its own.
  Rails.root.glob("config/routes/*.rb").sort.each { |file| draw file.basename(".rb").to_s }
end
