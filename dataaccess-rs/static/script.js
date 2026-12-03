const API_HOST = "";  // "http://localhost:5007/"
var user_str = "";  // The logged-in user
var user_is_direct = false;  // Direct login if it is not through Nostr
var workstatus = {};
var users = [];
var payments = {};
var blockstatus = {};

function round2(number) {
    return parseFloat(number).toFixed(2);
}

function round1(number) {
    return parseFloat(number).toFixed(1);
}

function shorten_string(s) {
    const l = s.length;
    if (l <= 9 + 4 + 2) {
        return s;
    }
    return s.substring(0, 9) + ".." + s.substring(l - 4, l);
}

function set_user(user, user_is_direct_in) {
    //console.log(user_str, user_is_direct_in);
    user_str = user;
    user_is_direct = user_is_direct_in;
    var user_display = user_str;
    if (user_is_direct) {
        user_display = user_display + " (direct)";
    }
    document.getElementById("user_name").textContent = user_display;

    // Hide/Show some parts
    const has_user = (user_str);
    document.getElementById("not_logged_in_pane").hidden = has_user;
    document.getElementById("logged_in_pane").hidden = !has_user;
    document.getElementById("user_count_row").hidden = has_user;
    document.getElementById("top_users_table").hidden = has_user;
}

function logout() {
    set_user('', false)
    document.getElementById('loginNostrButton').disabled = false;
    refresh();
}

function login_direct() {
    user = document.getElementById("user_input").value;
    set_user(user, true);
    refresh();
}

async function login_nostr() {
    if (!window.nostr) {
        console.log("❌ No Nostr extension detected! Please install a Nostr browser extension");
        return;
    }
    const loginButton = document.getElementById('loginNostrButton');
    loginButton.disabled = false;
    try {
        // Request public key from Nostr extension (NIP-07)
        const publicKeyHex = await window.nostr.getPublicKey();
        // console.log("public key", publicKey);

        if (publicKeyHex) {
            const publicKey = nostr_hex_to_npub(publicKeyHex);
            loginButton.disabled = true;
            set_user(publicKey, false);
            refresh();
        } else {
            console.log("❌ Failed to get public key");
        }
    } catch (error) {
        console.error('Error logging in with Nostr:', error);
    }
}

function grab_user_str_from_path() {
    const loc = window.location.toString();
    //console.log(loc);
    var index_of_user = loc.search("/user/");
    //console.log(index_of_user);
    if (index_of_user >= 0) {
        const user = loc.substring(index_of_user + 6); // "/user/"
        set_user(user, true);
        document.getElementById("user_input").value = user_str;
    }
}

async function get_workstatus() {
    var url = API_HOST + "/api/workstatus";
    if (user_str) {
        url += "?user=" + user_str;
    }
    //console.log(url);
    response = await fetch(url);
    workstatus = await response.json();
    //console.log(workstatus);
}

async function get_users() {
    const url = API_HOST + "/api/users";
    //console.log(url);
    response = await fetch(url);
    users = await response.json();
    //console.log(users);
}

async function get_paymentsstatus() {
    var url = API_HOST + "/api/payments";
    if (user_str) {
        url += "?user=" + user_str;
    }
    //console.log(url);
    response = await fetch(url);
    payments = await response.json();
    //console.log(payments);
}

async function get_blockstatus() {
    const url = API_HOST + "/api/blockstatus";
    //console.log(url);
    response = await fetch(url);
    blockstatus = await response.json();
    //console.log(blockstatus);
}

async function refresh_workstatus() {
    await get_workstatus();
    document.getElementById("recent_work_age").textContent = workstatus.recent_age;
    document.getElementById("work_count_5min").textContent = workstatus.count_5min;
    document.getElementById("work_count_1hr").textContent = workstatus.count_1hr;
    document.getElementById("work_count_1day").textContent = workstatus.count_1day;
    document.getElementById("work_count_7day").textContent = workstatus.count_7day;
    document.getElementById("hashrate_5min").textContent = round2(workstatus.hashrate_5min);
    document.getElementById("hashrate_1hr").textContent = round2(workstatus.hashrate_1hr);
    document.getElementById("hashrate_1day").textContent = round2(workstatus.hashrate_1day);
    document.getElementById("hashrate_7day").textContent = round2(workstatus.hashrate_7day);
    document.getElementById("user_count").textContent = workstatus.user_count_7d;
    document.getElementById("device_count").textContent = workstatus.user_device_7d;
}

async function refresh_users() {
    await get_users();
    table = "<tr><th>user</th><th>hashrate</th></tr>";
    for (u in users) {
        //console.log(users[u][1]);
        table += "<tr><td>" +
            shorten_string(users[u][0]) +
            "</td><td>" +
            round2(users[u][1]) +
            "</td></tr>";
    }
    //console.log(table);
    document.getElementById("top_users_table").innerHTML = table;
}

async function refresh_paymentsstatus() {
    await get_paymentsstatus();

    document.getElementById("paid_total").innerHTML = payments.total_paid;
    // document.getElementById("paid_total_fee").innerHTML = payments.total_paid_fee;

    table = "<tr><th>age (hr)</th><th>amount</th><th>status</th></tr>";
    for (p in payments.recent) {
        const p1 = payments.recent[p];
        //console.log(p1);
        table += "<tr><td>" +
            round1(p1['age_hr']) +
            "</td><td>" +
            p1['amount'] +
            "</td><td>" +
            p1['status'] +
            "</td></tr>";
    }
    //console.log(table);
    document.getElementById("payments_table").innerHTML = table;
}

async function refresh_blockstatus() {
    await get_blockstatus();
    const age_hr = (Math.round(parseInt(blockstatus.recent_age, 10) / 360) * 0.1).toFixed(1);
    document.getElementById("recent_block_age").textContent = age_hr;
    document.getElementById("block_earned_total").textContent = blockstatus.earned_total;
    document.getElementById("block_count_7d").textContent = blockstatus.count_7d;
    document.getElementById("block_earned_7d").textContent = blockstatus.earned_7d;
    //console.log(blockstatus)
    document.getElementById("hash_value").textContent = blockstatus.hash_value_7d;
}

async function refresh() {
    await refresh_workstatus();
    if (!user_str) {
        await refresh_users();
    }
    await refresh_paymentsstatus();
    await refresh_blockstatus();
}

async function init() {
    console.log("ZapPool!");

    var user_input = document.getElementById("user_input");
    user_input.addEventListener("keydown", function (e) {
        if (e.code === "Enter") {  //checks whether the pressed key is "Enter"
            login_direct();
        }
    });

    grab_user_str_from_path();
    // if (!user_str) {
    //     login_nostr_quiet();
    // }
    await refresh()
}
