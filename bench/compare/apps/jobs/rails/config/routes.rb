Rails.application.routes.draw do
  get "ping", to: "ping#show"
  resources :signups, only: :create
  resources :accounts, only: [] do
    resources :reports, only: :create
  end
  resources :reports, only: :show
end
