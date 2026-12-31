module ApplicationHelper
  # Integer cents as "1,234.50".
  def money(cents)
    units, hundredths = cents.abs.divmod(100)
    "#{"-" if cents.negative?}#{units.to_s.gsub(/(\d)(?=(\d{3})+\z)/, '\1,')}.#{format("%02d", hundredths)}"
  end
end
