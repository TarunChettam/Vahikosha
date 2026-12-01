//! "Push to Tally": write the entries the Owner or an Accountant pushed, one at a time.
//!
//! 1. Tell the server the entry is being sent (so a lost answer is known to be in doubt).
//! 2. Send it to Tally.
//! 3. Report what Tally said.
//!
//! An entry in doubt (sent, answer lost) is never sent blindly again: the connector first looks
//! for its REMOTEID in Tally, and reports it as created if Tally already has it.

use vk_tally::TallyClient;
use vk_tally::wire::PushResult;

use crate::server::Server;
use crate::sync::SyncError;

pub async fn run(tally: &TallyClient, server: &Server) -> Result<usize, SyncError> {
    let jobs = server.pushes().await?;
    let mut done = 0;
    for job in jobs {
        let company = company_of(&job.xml).unwrap_or_default();
        if job.retry
            && let Some((master_id, number)) =
                tally.find_by_remote_id(&company, &job.remote_id).await?
        {
            server
                .push_result(
                    &job.id,
                    &PushResult::Created {
                        voucher_number: number,
                        master_id: Some(master_id),
                    },
                )
                .await?;
            done += 1;
            continue;
        }
        server.push_sent(&job.id).await?;
        let r = tally.import(&job.xml).await?;
        let result = if r.created >= 1 && r.errors == 0 {
            let found = tally
                .find_by_remote_id(&company, &job.remote_id)
                .await
                .ok()
                .flatten();
            PushResult::Created {
                voucher_number: found.as_ref().and_then(|f| f.1.clone()),
                master_id: found.map(|f| f.0).or(r.last_voucher_id),
            }
        } else {
            PushResult::Refused {
                error: r
                    .error_text
                    .unwrap_or_else(|| "Tally did not accept the entry".into()),
            }
        };
        server.push_result(&job.id, &result).await?;
        done += 1;
    }
    Ok(done)
}

/// The company an import request is for (from its SVCURRENTCOMPANY).
fn company_of(xml: &str) -> Option<String> {
    let a = xml.find("<SVCURRENTCOMPANY>")? + "<SVCURRENTCOMPANY>".len();
    let b = xml[a..].find("</SVCURRENTCOMPANY>")? + a;
    Some(
        xml[a..b]
            .replace("&lt;", "<")
            .replace("&gt;", ">")
            .replace("&quot;", "\"")
            .replace("&apos;", "'")
            .replace("&amp;", "&"),
    )
}
