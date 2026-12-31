Rails.application.routes.draw do
  get "ping", to: "ping#show"

  # One file per domain in config/routes/.
  draw :g00
  draw :g01
end
