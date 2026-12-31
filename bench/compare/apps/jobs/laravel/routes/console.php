<?php

use App\Tasks\SweepDormantAccounts;
use Illuminate\Support\Facades\Schedule;

Schedule::call(new SweepDormantAccounts)->everyFiveSeconds();
