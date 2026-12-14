use crate::common::PaymentResult;

use cln_rpc::ClnRpc;
use cln_rpc::model::{requests, responses};
use hex_conservative::display::DisplayHex;
use nostr::hashes::{Hash, sha256};

use std::env;
use std::error::Error;
use std::fs;

// from pyln.client import LightningRpc
// import os

fn get_rpc_path() -> Result<String, Box<dyn Error>> {
    // Create an instance of the LightningRpc object
    // clnrpc = LightningRpc("/tmp/lightning1/lightning-rpc")
    let user = env::var("USER")?;
    // print(f"user: {user}")
    let rpc_pipe_path = format!("/home/{user}/.lightning/{user}/lightning-rpc");
    // print(f"rpc_pipe_path {rpc_pipe_path}")
    if !fs::exists(&rpc_pipe_path).unwrap_or(false) {
        let msg = format!(
            "ERROR: RPC pipe doesn't exists, CLN not runnig or not accessible, pipe '{rpc_pipe_path}' user '{user}'"
        );
        println!("{msg}");
        Err(msg.into())
    } else {
        Ok(rpc_pipe_path)
    }
}

/// May throw
pub async fn pay_invoice(
    invoice: &str,
    _amnt_msat: u64,
    _label: &str, // not supported by xpay
) -> Result<PaymentResult, Box<dyn Error>> {
    let rpc_pipe_path = match get_rpc_path() {
        Err(e) => {
            return Ok(PaymentResult::new(
                false,
                true,
                0,
                &e.to_string(),
                "",
                "",
                0,
                0,
                "",
            ));
        }
        Ok(p) => p,
    };
    let mut rpc = ClnRpc::new(rpc_pipe_path).await?;

    let info_req = requests::GetinfoRequest {};
    let info_resp: responses::GetinfoResponse = rpc.call_typed(&info_req).await?;
    println!("info {:?}", info_resp);
    // funds = clnrpc.listfunds()
    // print(funds)

    let pay_req = requests::XpayRequest {
        invstring: invoice.to_string(),
        amount_msat: None,
        layers: None,
        maxdelay: None,
        maxfee: None,
        partial_msat: None,
        retry_for: None,
    };
    // Note: xpay has no status in the response, any failure is returned as an RPC error
    let pay_resp: responses::XpayResponse = rpc.call_typed(&pay_req).await?;

    let amount_sent_msat = pay_resp.amount_sent_msat.msat();
    let amount_msat = pay_resp.amount_msat.msat();
    let preimage_bytes = pay_resp.payment_preimage.to_vec();
    // xpay does not return the payment hash, compute it from the preimage
    let payment_hash = sha256::Hash::hash(&preimage_bytes).to_string();
    let payment_preimage = preimage_bytes.to_lower_hex_string();
    println!(
        "DEBUG: CLN response: {} {} {} {} {:?}",
        amount_sent_msat, amount_msat, payment_hash, payment_preimage, pay_resp
    );

    let fee = (amount_sent_msat - amount_msat) as u32;
    let reference = format!("{payment_preimage} {payment_hash}");

    Ok(PaymentResult::new(
        true,
        false,
        0,
        "OK",
        "",
        "",
        amount_sent_msat,
        fee,
        &reference,
    ))
}

// Get node info
#[allow(dead_code)]
async fn get_info() -> Result<responses::GetinfoResponse, Box<dyn Error>> {
    let rpc_pipe_path = match get_rpc_path() {
        Err(e) => return Err(format!("CLN not runnig or not accessible, {:?}", e).into()),
        Ok(p) => p,
    };
    let mut rpc = ClnRpc::new(rpc_pipe_path).await?;

    let info_req = requests::GetinfoRequest {};
    let info_resp: responses::GetinfoResponse = rpc.call_typed(&info_req).await?;
    println!("info {:?}", info_resp);

    Ok(info_resp)
}

// Get funds info
async fn get_funds_info() -> Result<responses::ListfundsResponse, Box<dyn Error>> {
    let rpc_pipe_path = match get_rpc_path() {
        Err(e) => return Err(format!("CLN not runnig or not accessible, {:?}", e).into()),
        Ok(p) => p,
    };
    let mut rpc = ClnRpc::new(rpc_pipe_path).await?;

    let funds_req = requests::ListfundsRequest { spent: None };
    let funds_resp: responses::ListfundsResponse = rpc.call_typed(&funds_req).await?;
    Ok(funds_resp)
}

pub async fn print_node_info() -> Result<(), Box<dyn Error>> {
    // info = get_info()
    // print("LN node info:")
    // print(info)
    let funds = get_funds_info().await?;
    println!("");
    println!("LN node funds info:");
    println!("{:?}", funds);
    Ok(())
}
