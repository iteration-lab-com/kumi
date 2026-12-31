#!/usr/bin/env python3
"""Write the Rails implementation of the scale app (../SPEC.md): a namespace per domain, a controller with its test per endpoint.

    python3 gen.py <out dir> [endpoints=300] [per_domain=25]
"""

import sys
from pathlib import Path

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE.parent))
import scale_gen  # noqa: E402


# What this generator writes, and what building, checking and testing leave behind: patterns relative to the app's folder.
GENERATED = ["config/routes.rb", "config/routes", "app/controllers/g*", "test/controllers/g*", "scale.json"]
BUILD_OUTPUT = ["vendor", "tmp", "log", "storage", "*.db*"]


def controller(e):
    model, one, t = e.one.capitalize(), e.one, e.table
    marker = " # bench-edit" if e.n == 0 else ""
    return f'''module {e.domain.capitalize()}
  # POST {e.path}/:id: adjust a row in {t} and post the change to the ledger.
  class {e.name.capitalize()}Controller < ApplicationController
    MIN_AMOUNT = {e.min}
    MAX_AMOUNT = {e.max}{marker}
    MAX_NOTE = {scale_gen.MAX_NOTE}

    def create
      amount, note = params[:amount], params[:note]
      raise ActionController::BadRequest, "amount: must be from #{{MIN_AMOUNT}} to #{{MAX_AMOUNT}}" unless amount.is_a?(Integer) && amount.between?(MIN_AMOUNT, MAX_AMOUNT)
      raise ActionController::BadRequest, "note: must be text of at most #{{MAX_NOTE}} characters" unless note.is_a?(String) && note.length <= MAX_NOTE
      return render json: {{ error: "zero_amount", message: "The change must not be zero." }}, status: :unprocessable_content if amount.zero?

      {one} = entries = nil
      {model}.transaction do
        {one} = {model}.owned_by(actor_id).find(params[:id])
        {one}.update!(amount: {one}.amount + amount)
        LedgerEntry.create!(source: "{t}", ref_id: {one}.id, amount: amount, note: note)
        entries = LedgerEntry.of({one}).count
      end
      render json: {{ id: {one}.id, total: {one}.amount, entries: entries }}
    end
  end
end
'''


def test(e):
    helper = f"{e.domain}_{e.name}_path"
    return f'''require "test_helper"

module {e.domain.capitalize()}
  class {e.name.capitalize()}ControllerTest < ActionDispatch::IntegrationTest
    test "adds and posts" do
      post {helper}({e.table}(:mine)), params: {{ amount: 50, note: "a" }}, as: :json, headers: as(7)
      assert_response :ok
      assert_equal '{{"id":1,"total":150,"entries":1}}', response.body
      assert_equal 150, {e.table}(:mine).reload.amount
    end

    test "hides other owners" do
      post {helper}({e.table}(:theirs)), params: {{ amount: 50, note: "a" }}, as: :json, headers: as(7)
      assert_response :not_found
      assert_equal "not_found", response.parsed_body["error"]
    end

    test "rejects a zero change" do
      post {helper}({e.table}(:mine)), params: {{ amount: 0, note: "a" }}, as: :json, headers: as(7)
      assert_response :unprocessable_content
      assert_equal "zero_amount", response.parsed_body["error"]
    end
  end
end
'''


def routes(domains):
    draws = "".join(f"  draw :{d}\n" for d in domains)
    return f'''Rails.application.routes.draw do
  get "ping", to: "ping#show"

  # One file per domain in config/routes/.
{draws}end
'''


def domain_routes(domain, eps):
    posts = "".join(f'  post "{e.name}/:id", to: "{e.name}#create", as: :{e.name}\n' for e in eps)
    return f"namespace :{domain} do\n{posts}end\n"


def generate(out, eps, per):
    domains = scale_gen.by_domain(eps)
    out.write("config/routes.rb", routes(domains))
    for domain, own in domains.items():
        out.write(f"config/routes/{domain}.rb", domain_routes(domain, own))
        for e in own:
            out.write(f"app/controllers/{domain}/{e.name}_controller.rb", controller(e))
            out.write(f"test/controllers/{domain}/{e.name}_controller_test.rb", test(e))
            out.edit(e, f"app/controllers/{domain}/{e.name}_controller.rb", "MAX_AMOUNT =")
    out.manifest(eps, per, tests_per_endpoint=3)


if __name__ == "__main__":
    scale_gen.main(generate, HERE, GENERATED, BUILD_OUTPUT)
