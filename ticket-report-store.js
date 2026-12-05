'use strict';

const oracledb = require('oracledb');

const CREATE_TABLE_SQL = `
  CREATE TABLE UKQMS_TICKET_REPORT (
    TICKET_ID VARCHAR2(12) PRIMARY KEY,
    ENVIRONMENT VARCHAR2(8) NOT NULL,
    TICKET_DATE CHAR(8) NOT NULL,
    TICKET_NUMBER NUMBER(6) NOT NULL,
    COUNTRY_CODE CHAR(3) NOT NULL,
    ISSUED_AT_MS NUMBER(13) NOT NULL,
    FIRST_CALLED_AT_MS NUMBER(13),
    COMPLETED_AT_MS NUMBER(13),
    COUNTER_NO NUMBER(2),
    STATUS VARCHAR2(12) NOT NULL,
    IS_VISIBLE NUMBER(1) DEFAULT 1 NOT NULL,
    UPDATED_AT_MS NUMBER(13) NOT NULL,
    CONSTRAINT UQ_UKQMS_TICK_DAY UNIQUE (ENVIRONMENT, TICKET_DATE, COUNTRY_CODE, TICKET_NUMBER),
    CONSTRAINT CK_UKQMS_TICK_STATUS CHECK (
      STATUS IN ('WAITING', 'CALLED', 'HELD', 'RETURNED', 'DONE', 'AWAY', 'CANCELLED', 'REJECT')
    ),
    CONSTRAINT CK_UKQMS_TICK_ENV CHECK (ENVIRONMENT IN ('UAT', 'PROD')),
    CONSTRAINT CK_UKQMS_TICK_VISIBLE CHECK (IS_VISIBLE IN (0, 1))
  )
`;

const STATUS_CHECK_MIGRATION_SQL = `DECLARE
  constraint_count NUMBER;
BEGIN
  SELECT COUNT(*) INTO constraint_count FROM USER_CONSTRAINTS
   WHERE TABLE_NAME = 'UKQMS_TICKET_REPORT' AND CONSTRAINT_NAME = 'CK_UKQMS_TICK_STATUS_V2';
  IF constraint_count = 0 THEN
    EXECUTE IMMEDIATE 'ALTER TABLE UKQMS_TICKET_REPORT ADD CONSTRAINT CK_UKQMS_TICK_STATUS_V2 CHECK (STATUS IN (''WAITING'', ''CALLED'', ''HELD'', ''RETURNED'', ''DONE'', ''AWAY'', ''CANCELLED'', ''REJECT''))';
  END IF;
  SELECT COUNT(*) INTO constraint_count FROM USER_CONSTRAINTS
   WHERE TABLE_NAME = 'UKQMS_TICKET_REPORT' AND CONSTRAINT_NAME = 'CK_UKQMS_TICK_STATUS';
  IF constraint_count > 0 THEN
    EXECUTE IMMEDIATE 'ALTER TABLE UKQMS_TICKET_REPORT DROP CONSTRAINT CK_UKQMS_TICK_STATUS';
  END IF;
END;`;

const VISIBLE_COLUMN_MIGRATION_SQL = `DECLARE
  column_count NUMBER;
  constraint_count NUMBER;
BEGIN
  SELECT COUNT(*) INTO column_count FROM USER_TAB_COLUMNS
   WHERE TABLE_NAME = 'UKQMS_TICKET_REPORT' AND COLUMN_NAME = 'IS_VISIBLE';
  IF column_count = 0 THEN
    EXECUTE IMMEDIATE 'ALTER TABLE UKQMS_TICKET_REPORT ADD (IS_VISIBLE NUMBER(1) DEFAULT 1 NOT NULL)';
  END IF;
  SELECT COUNT(*) INTO constraint_count FROM USER_CONSTRAINTS
   WHERE TABLE_NAME = 'UKQMS_TICKET_REPORT' AND CONSTRAINT_NAME = 'CK_UKQMS_TICK_VISIBLE';
  IF constraint_count = 0 THEN
    EXECUTE IMMEDIATE 'ALTER TABLE UKQMS_TICKET_REPORT ADD CONSTRAINT CK_UKQMS_TICK_VISIBLE CHECK (IS_VISIBLE IN (0, 1))';
  END IF;
END;`;

const UPSERT_TICKET_SQL = `
  MERGE INTO UKQMS_TICKET_REPORT dst
  USING (SELECT :ticketId AS TICKET_ID FROM DUAL) src
  ON (dst.TICKET_ID = src.TICKET_ID)
  WHEN MATCHED THEN UPDATE SET
    dst.TICKET_DATE = :ticketDate,
    dst.ENVIRONMENT = :environment,
    dst.TICKET_NUMBER = :ticketNumber,
    dst.COUNTRY_CODE = :countryCode,
    dst.ISSUED_AT_MS = :issuedAtMs,
    dst.FIRST_CALLED_AT_MS = COALESCE(dst.FIRST_CALLED_AT_MS, :firstCalledAtMs),
    dst.COMPLETED_AT_MS = :completedAtMs,
    dst.COUNTER_NO = :counterNo,
    dst.STATUS = :status,
    dst.UPDATED_AT_MS = :updatedAtMs
  WHEN NOT MATCHED THEN INSERT (
    TICKET_ID, ENVIRONMENT, TICKET_DATE, TICKET_NUMBER, COUNTRY_CODE, ISSUED_AT_MS,
    FIRST_CALLED_AT_MS, COMPLETED_AT_MS, COUNTER_NO, STATUS, UPDATED_AT_MS
  ) VALUES (
    :ticketId, :environment, :ticketDate, :ticketNumber, :countryCode, :issuedAtMs,
    :firstCalledAtMs, :completedAtMs, :counterNo, :status, :updatedAtMs
  )
`;

const RECENT_WAIT_SQL = `
  SELECT COUNTRY_CODE, ISSUED_AT_MS, FIRST_CALLED_AT_MS, AHEAD_COUNT
  FROM (
    SELECT COUNTRY_CODE, ISSUED_AT_MS, FIRST_CALLED_AT_MS,
           COUNT(FIRST_CALLED_AT_MS) OVER (
             PARTITION BY TICKET_DATE
             ORDER BY ISSUED_AT_MS, TICKET_ID
             ROWS BETWEEN UNBOUNDED PRECEDING AND 1 PRECEDING
           ) AS AHEAD_COUNT
    FROM UKQMS_TICKET_REPORT
    WHERE IS_VISIBLE = 1 AND ENVIRONMENT = :environment AND TICKET_DATE >= :fromDate
  )
  WHERE FIRST_CALLED_AT_MS IS NOT NULL AND ISSUED_AT_MS IS NOT NULL AND FIRST_CALLED_AT_MS > ISSUED_AT_MS
`;

const SELECT_TICKETS_SQL = `
  SELECT TICKET_ID, TICKET_DATE, TICKET_NUMBER, COUNTRY_CODE, ISSUED_AT_MS,
         FIRST_CALLED_AT_MS, COMPLETED_AT_MS, COUNTER_NO, STATUS
  FROM UKQMS_TICKET_REPORT
  WHERE IS_VISIBLE = 1 AND ENVIRONMENT = :environment AND TICKET_DATE BETWEEN :fromDate AND :toDate
  ORDER BY ISSUED_AT_MS, TICKET_ID
`;

function createTicketReportStore(config) {
  let poolPromise = null;
  let schemaPromise = null;
  let writeQueue = Promise.resolve();

  async function getPool() {
    const missing = [
      ['DB_PASSWORD', config.password],
      ['DB_CONNECT_STRING', config.connectString],
      ['TNS_ADMIN', config.configDir],
    ].filter(([, value]) => !value).map(([name]) => name);
    if (missing.length) throw new Error(`Missing Oracle settings: ${missing.join(', ')}`);

    if (!poolPromise) {
      poolPromise = oracledb.createPool({
        user: config.user,
        password: config.password,
        connectString: config.connectString,
        configDir: config.configDir,
        walletLocation: config.configDir,
        ...(config.walletPassword ? { walletPassword: config.walletPassword } : {}),
        poolMin: 0,
        poolMax: 4,
        poolIncrement: 1,
      });
    }

    try {
      return await poolPromise;
    } catch (error) {
      poolPromise = null;
      throw error;
    }
  }

  async function withConnection(callback) {
    const pool = await getPool();
    const connection = await pool.getConnection();
    try {
      return await callback(connection);
    } finally {
      await connection.close();
    }
  }

  async function ensureSchema() {
    if (!schemaPromise) {
      schemaPromise = (async () => {
        await withConnection(async (connection) => {
          try {
            await connection.execute(CREATE_TABLE_SQL);
          } catch (error) {
            if (error.errorNum !== 955) throw error;
          }
          await connection.execute(STATUS_CHECK_MIGRATION_SQL);
          await connection.execute(VISIBLE_COLUMN_MIGRATION_SQL);
        });
      })();
    }

    try {
      await schemaPromise;
    } catch (error) {
      schemaPromise = null;
      throw error;
    }
  }

  async function checkConnection() {
    return withConnection(async (connection) => {
      const result = await connection.execute('SELECT USER FROM DUAL');
      return result.rows[0][0];
    });
  }

  function saveTicket(ticket) {
    const record = {
      ticketId: ticket.id,
      environment: ticket.environment,
      ticketDate: ticket.dateKey,
      ticketNumber: ticket.number,
      countryCode: ticket.country,
      issuedAtMs: ticket.issuedAt,
      firstCalledAtMs: { val: ticket.firstCalledAt, type: oracledb.NUMBER },
      completedAtMs: { val: ticket.completedAt, type: oracledb.NUMBER },
      counterNo: { val: ticket.counterNo, type: oracledb.NUMBER },
      status: ticket.status,
      updatedAtMs: Date.now(),
    };

    const write = writeQueue.catch(() => {}).then(async () => {
      await ensureSchema();
      return withConnection((connection) => connection.execute(UPSERT_TICKET_SQL, record, { autoCommit: true }));
    });
    writeQueue = write;
    return write;
  }

  async function listTickets(fromDate, toDate) {
    await writeQueue;
    await ensureSchema();
    return withConnection(async (connection) => {
      const result = await connection.execute(
        SELECT_TICKETS_SQL,
        { environment: config.environment, fromDate, toDate },
        { outFormat: oracledb.OUT_FORMAT_OBJECT }
      );
      return result.rows || [];
    });
  }

  async function recentWaitSamples(fromDate) {
    await writeQueue;
    await ensureSchema();
    return withConnection(async (connection) => {
      const result = await connection.execute(
        RECENT_WAIT_SQL,
        { environment: config.environment, fromDate },
        { outFormat: oracledb.OUT_FORMAT_OBJECT }
      );
      return result.rows || [];
    });
  }

  async function hideTickets(ids) {
    await writeQueue;
    await ensureSchema();
    return withConnection(async (connection) => {
      const result = await connection.executeMany(
        'UPDATE UKQMS_TICKET_REPORT SET IS_VISIBLE = 0 WHERE TICKET_ID = :ticketId AND ENVIRONMENT = :environment AND IS_VISIBLE = 1',
        ids.map((ticketId) => ({ ticketId, environment: config.environment })),
        { autoCommit: true }
      );
      return result.rowsAffected || 0;
    });
  }

  async function close() {
    await writeQueue.catch(() => {});
    if (!poolPromise) return;
    const pool = await poolPromise;
    await pool.close(5);
    poolPromise = null;
  }

  return { checkConnection, saveTicket, listTickets, recentWaitSamples, hideTickets, close };
}

module.exports = { createTicketReportStore };
