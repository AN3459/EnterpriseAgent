use rusqlite::{Connection, params};
pub fn setup(c: &Connection) {
    c.execute_batch(include_str!("../../src/execution.sql"))
        .unwrap();
    c.execute_batch(ea_gateway::desktop_policy::SCHEMA).unwrap();
    for host in ["h", "other"] {
        c.execute("INSERT INTO desktop_hosts(host_id,trust_domain,registration_id,bridge_instance,console_generation,state,last_seen_ms) VALUES(?1,'d',?1,'instance',1,'ready',0)",[host]).unwrap();
    }
    for i in 0..20 {
        c.execute("INSERT INTO task_runs(run_id,root_run_id,session_id,requester_id,agent_id,department_id,source,request_key,input_digest,payload_json,state,deadline,created_at_ms,updated_at_ms) VALUES(?1,?1,?1,?1,?1,'d','human',?1,'','{}','running',300000,0,0)",[i.to_string()]).unwrap();
        c.execute("INSERT INTO queue_entries(queue_id,run_id,lane_id,lease_owner,lease_epoch,lease_until) VALUES(?1,?1,?1,'owner',1,300000)",params![i.to_string()]).unwrap();
    }
}
