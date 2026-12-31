#!/bin/sh
# Prints, one path per line, the packages a server needs: what `composer install --no-dev`
# installs (Composer's autoloader and every package that is not a development package), and
# the FrankenPHP binary. The harness adds up their sizes.
set -eu
cd "$(dirname "$0")"
readlink -f "${FRANKENPHP:-${KUMI_BENCH_TOOLS:-$HOME/.cache/kumi-bench-tools}/frankenphp-1.14.1/frankenphp}"
bin/php -r '
  $installed = json_decode(file_get_contents("vendor/composer/installed.json"), true);
  $vendor = getcwd()."/vendor/";
  echo $vendor, "autoload.php\n", $vendor, "composer\n";
  foreach ($installed["packages"] as $package) {
      if (! in_array($package["name"], $installed["dev-package-names"])) {
          echo $vendor, $package["name"], "\n";
      }
  }
'
